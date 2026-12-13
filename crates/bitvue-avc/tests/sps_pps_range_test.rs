//! Range checks on SPS/PPS syntax elements that later feed shifts and additions (#811, #812).
//!
//! - `log2_max_frame_num_minus4`, `log2_max_pic_order_cnt_lsb_minus4`: 0..=12 (7.4.2.1.1).
//! - scaling list `delta_scale`: -128..=127 (7.4.2.1.1.1).
//! - the slice group map of a PPS is read to its end (7.3.2.2, #648).
//!
//! Streams are built bit by bit so every test controls exactly which value reaches the parser.

use std::collections::HashMap;

use bitvue_avc::nal::NalUnitType;
use bitvue_avc::{parse_avc, parse_nal_units, parse_pps, parse_slice_header, parse_sps, AvcError};
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// Bit writer
// ---------------------------------------------------------------------------

#[derive(Default)]
struct BitWriter {
    bits: Vec<bool>,
}

impl BitWriter {
    fn u(&mut self, n: u32, v: u64) -> &mut Self {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
        self
    }

    fn flag(&mut self, b: bool) -> &mut Self {
        self.bits.push(b);
        self
    }

    fn ue(&mut self, v: u64) -> &mut Self {
        let code = v + 1;
        let len = 64 - code.leading_zeros();
        self.u(len - 1, 0);
        self.u(len, code)
    }

    fn se(&mut self, v: i64) -> &mut Self {
        let code = if v > 0 {
            (2 * v - 1) as u64
        } else {
            (-2 * v) as u64
        };
        self.ue(code)
    }

    /// rbsp_trailing_bits() + byte alignment.
    fn finish(&mut self) -> Vec<u8> {
        self.bits.push(true);
        while !self.bits.len().is_multiple_of(8) {
            self.bits.push(false);
        }
        self.bits
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
            .collect()
    }
}

/// Insert emulation prevention bytes and prepend a start code and NAL header.
fn annexb_nal(header: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, header];
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

// ---------------------------------------------------------------------------
// Minimal SPS / PPS / slice builders
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct SpsSpec {
    log2_max_frame_num_minus4: u64,
    poc_type: u64,
    log2_max_poc_lsb_minus4: u64,
    /// High profile with a scaling matrix: each entry is one list's deltas, `None` = not present.
    scaling_lists: Option<Vec<Option<Vec<i64>>>>,
    /// chroma_format_idc 3 (12 scaling lists) instead of 1 (8 lists); High profile only.
    yuv444: bool,
    /// > 0 selects High 10 profile syntax.
    bit_depth_luma_minus8: u64,
}

fn write_lists(w: &mut BitWriter, lists: &[Option<Vec<i64>>]) {
    for list in lists {
        w.flag(list.is_some());
        for &d in list.iter().flatten() {
            w.se(d);
        }
    }
}

fn sps_rbsp(spec: &SpsSpec) -> Vec<u8> {
    let mut w = BitWriter::default();
    let high = spec.scaling_lists.is_some() || spec.yuv444 || spec.bit_depth_luma_minus8 > 0;
    let profile = if !high {
        66
    } else if spec.yuv444 {
        244
    } else if spec.bit_depth_luma_minus8 > 0 {
        110
    } else {
        100
    };
    w.u(8, profile).u(8, 0).u(8, 30).ue(0);
    if high {
        if spec.yuv444 {
            w.ue(3).flag(false); // 4:4:4, no separate colour planes
        } else {
            w.ue(1); // 4:2:0
        }
        w.ue(spec.bit_depth_luma_minus8).ue(0).flag(false); // bit depths, no bypass
        w.flag(spec.scaling_lists.is_some());
        if let Some(lists) = &spec.scaling_lists {
            write_lists(&mut w, lists);
        }
    }
    w.ue(spec.log2_max_frame_num_minus4).ue(spec.poc_type);
    match spec.poc_type {
        0 => {
            w.ue(spec.log2_max_poc_lsb_minus4);
        }
        // delta_pic_order_always_zero, offsets, empty ref-frame cycle
        1 => {
            w.flag(false).se(0).se(0).ue(0);
        }
        _ => {}
    }
    w.ue(1) // max_num_ref_frames
        .flag(false) // gaps
        .ue(1) // width - 1
        .ue(1) // height - 1
        .flag(true) // frame_mbs_only
        .flag(true) // direct_8x8
        .flag(false) // cropping
        .flag(false); // vui
    w.finish()
}

fn pps_rbsp(lists: Option<&[Option<Vec<i64>>]>, transform_8x8: bool, second_cqp: i64) -> Vec<u8> {
    pps_rbsp_qp([0, 0, 0], lists.map(|l| (l, transform_8x8, second_cqp)))
}

/// (scaling lists, transform_8x8_mode_flag, second_chroma_qp_index_offset).
type PpsTail<'a> = (&'a [Option<Vec<i64>>], bool, i64);

/// `qp` = [pic_init_qp_minus26, pic_init_qs_minus26, chroma_qp_index_offset]; `tail` = optional
/// (scaling lists, transform_8x8_mode_flag, second_chroma_qp_index_offset).
fn pps_rbsp_qp(qp: [i64; 3], tail: Option<PpsTail<'_>>) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(false).ue(0); // ids, CAVLC, no bottom poc, 1 slice group
    w.ue(0).ue(0).flag(false).u(2, 0); // ref idx, weights
    w.se(qp[0]).se(qp[1]).se(qp[2]);
    w.flag(false).flag(false).flag(false); // deblock ctrl, constrained intra, redundant
    if let Some((lists, transform_8x8, second_cqp)) = tail {
        w.flag(transform_8x8).flag(!lists.is_empty());
        write_lists(&mut w, lists);
        w.se(second_cqp);
    }
    w.finish()
}

/// I slice, nal_ref_idc 0 (no dec_ref_pic_marking), frame-only, POC type as given.
fn slice_rbsp(
    idr: bool,
    frame_num_bits: u32,
    frame_num: u64,
    poc_bits: Option<(u32, u64)>,
) -> Vec<u8> {
    slice_rbsp_qp(idr, frame_num_bits, frame_num, poc_bits, 0)
}

fn slice_rbsp_qp(
    idr: bool,
    frame_num_bits: u32,
    frame_num: u64,
    poc_bits: Option<(u32, u64)>,
    slice_qp_delta: i64,
) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(7).ue(0).u(frame_num_bits, frame_num);
    if idr {
        w.ue(0);
    }
    if let Some((n, v)) = poc_bits {
        w.u(n, v);
    }
    w.se(slice_qp_delta);
    w.finish()
}

/// Entries in SPS/PPS scaling list `i`: 4x4 for 0..5, 8x8 after (7.3.2.1.1).
fn list_size(i: usize) -> usize {
    if i < 6 {
        16
    } else {
        64
    }
}

/// The deltas the parser actually reads for a list of `size` entries: it stops once next_scale is 0.
fn consumed(deltas: &[i64], size: usize) -> Vec<i64> {
    let (mut last, mut next) = (8i64, 8i64);
    let mut out = Vec::new();
    for i in 0..size {
        if next != 0 {
            let d = deltas[i % deltas.len()];
            out.push(d);
            next = (last + d + 256) % 256;
        }
        if next != 0 {
            last = next;
        }
    }
    out
}

/// A delta in range that sends `last` to 0, so the parser stops reading the list.
fn terminator(deltas: &[i64]) -> Vec<i64> {
    let mut last = 8i64;
    let mut out = Vec::new();
    for &d in deltas {
        let next = (last + d + 256) % 256;
        out.push(d);
        if next == 0 {
            return out;
        }
        last = next;
    }
    out.push(if last <= 128 { -last } else { 256 - last });
    out
}

/// The longest prefix of `deltas` that keeps next_scale != 0, so the parser reads one more delta.
fn nonzero_prefix(deltas: &[i64]) -> Vec<i64> {
    let mut last = 8i64;
    let mut out = Vec::new();
    for &d in deltas {
        let next = (last + d + 256) % 256;
        if next == 0 {
            break;
        }
        out.push(d);
        last = next;
    }
    out
}

fn is_invalid_sps(r: &Result<bitvue_avc::Sps, AvcError>) -> bool {
    matches!(r, Err(AvcError::InvalidSps(_)))
}

/// The error names the out-of-range value itself, so a desync that fails later does not count.
fn rejects_delta<T>(r: &Result<T, AvcError>, d: i64) -> bool {
    let needle = format!("delta_scale {d} ");
    matches!(r, Err(AvcError::InvalidSps(m) | AvcError::InvalidPps(m)) if m.starts_with(&needle))
}

fn is_invalid_pps(r: &Result<bitvue_avc::Pps, AvcError>) -> bool {
    matches!(r, Err(AvcError::InvalidPps(_)))
}

// ---------------------------------------------------------------------------
// #811: log2_max_frame_num_minus4 / log2_max_pic_order_cnt_lsb_minus4
// ---------------------------------------------------------------------------

#[test]
fn log2_fields_accept_spec_bounds() {
    for v in [0u64, 12] {
        let sps = parse_sps(&sps_rbsp(&SpsSpec {
            log2_max_frame_num_minus4: v,
            log2_max_poc_lsb_minus4: v,
            ..Default::default()
        }))
        .unwrap();
        assert_eq!(sps.log2_max_frame_num_minus4 as u64, v);
        assert_eq!(sps.log2_max_pic_order_cnt_lsb_minus4 as u64, v);
    }
}

#[test]
fn log2_max_frame_num_out_of_range_is_rejected() {
    // 13 = first invalid; 28 = 1 << 32 in POC; 252 = u8 `+ 4` overflow; 256 = `as u8` wraps to 0;
    // u32::MAX - 1 = largest ue the reader returns.
    for v in [13u64, 27, 28, 252, 256, u32::MAX as u64 - 1] {
        for poc_type in [0, 1, 2] {
            let r = parse_sps(&sps_rbsp(&SpsSpec {
                log2_max_frame_num_minus4: v,
                poc_type,
                ..Default::default()
            }));
            assert!(is_invalid_sps(&r), "frame_num {v} poc {poc_type}: {r:?}");
        }
    }
}

#[test]
fn log2_max_poc_lsb_out_of_range_is_rejected() {
    for v in [13u64, 27, 28, 252, 256, u32::MAX as u64 - 1] {
        let r = parse_sps(&sps_rbsp(&SpsSpec {
            log2_max_poc_lsb_minus4: v,
            ..Default::default()
        }));
        assert!(is_invalid_sps(&r), "poc lsb {v}: {r:?}");
    }
}

/// Before the fix these streams reached `1 << 32` in POC derivation (debug panic, wrong POC in release).
#[test]
fn stream_with_oversized_log2_fields_does_not_panic() {
    for (frame, poc_type, lsb) in [(28u64, 2u64, 0u64), (28, 1, 0), (0, 0, 28), (0, 0, 27)] {
        let spec = SpsSpec {
            log2_max_frame_num_minus4: frame,
            poc_type,
            log2_max_poc_lsb_minus4: lsb,
            ..Default::default()
        };
        let fbits = frame as u32 + 4;
        let poc = (poc_type == 0).then_some((lsb as u32 + 4, 1));
        let mut data = annexb_nal(0x67, &sps_rbsp(&spec));
        data.extend(annexb_nal(0x68, &pps_rbsp(None, false, 0)));
        data.extend(annexb_nal(
            0x05,
            &slice_rbsp(true, fbits, 0, poc.map(|(n, _)| (n, 0))),
        ));
        data.extend(annexb_nal(0x01, &slice_rbsp(false, fbits, 1, poc)));
        let stream = parse_avc(&data).unwrap();
        assert!(stream.sps_map.is_empty(), "invalid SPS must not be kept");
        assert!(stream.slices.is_empty());
    }
}

#[test]
fn slice_reads_frame_num_and_poc_lsb_with_max_length() {
    // 12 + 4 = 16 bits each, the widest the spec allows.
    let spec = SpsSpec {
        log2_max_frame_num_minus4: 12,
        log2_max_poc_lsb_minus4: 12,
        ..Default::default()
    };
    let sps = parse_sps(&sps_rbsp(&spec)).unwrap();
    let pps = parse_pps(&pps_rbsp(None, false, 0)).unwrap();
    let sps_map = HashMap::from([(0u8, sps)]);
    let pps_map = HashMap::from([(0u8, pps)]);
    let rbsp = slice_rbsp(false, 16, 0xFFFF, Some((16, 0xABCD)));
    let h = parse_slice_header(&rbsp, &sps_map, &pps_map, NalUnitType::NonIdrSlice, 0).unwrap();
    assert_eq!(h.frame_num, 0xFFFF);
    assert_eq!(h.pic_order_cnt_lsb, 0xABCD);
}

// ---------------------------------------------------------------------------
// #812: scaling list delta_scale
// ---------------------------------------------------------------------------

/// PPS lists 0..5 hold 16 entries, so a full list exercises every read.
fn pps_one_list(deltas: Vec<i64>) -> Vec<u8> {
    let mut lists = vec![None; 6];
    lists[0] = Some(deltas);
    pps_rbsp(Some(&lists), false, 5)
}

#[test]
fn pps_delta_scale_bounds_are_accepted() {
    for d in [-128i64, 127] {
        let pps = parse_pps(&pps_one_list(consumed(&[d], 16))).unwrap();
        assert!(pps.pic_scaling_matrix_present_flag);
        assert_eq!(pps.second_chroma_qp_index_offset, 5, "delta {d} desynced");
    }
}

#[test]
fn pps_delta_scale_out_of_range_is_rejected() {
    // i32::MAX overflowed `last + delta + 256`; -(2^31 - 1) is the most negative se the reader returns.
    for d in [-129i64, 128, i32::MAX as i64, -(i32::MAX as i64)] {
        let r = parse_pps(&pps_one_list(vec![d]));
        assert!(
            is_invalid_pps(&r) && rejects_delta(&r, d),
            "delta {d}: {r:?}"
        );
    }
}

#[test]
fn pps_delta_scale_out_of_range_late_in_list_is_rejected() {
    // A bad value after valid ones, in an 8x8 list (index 6, 64 entries).
    let mut deltas = consumed(&[1], 10);
    deltas.push(128);
    let mut lists = vec![None; 8];
    lists[6] = Some(deltas);
    let r = parse_pps(&pps_rbsp(Some(&lists), true, 0));
    assert!(is_invalid_pps(&r) && rejects_delta(&r, 128), "{r:?}");
}

#[test]
fn sps_delta_scale_bounds_are_accepted() {
    // Each list ends with next_scale = 0, so the list length the parser assumes does not matter.
    let mut lists = vec![None; 8];
    lists[0] = Some(terminator(&[127, -128]));
    lists[7] = Some(terminator(&[-128, 127]));
    let sps = parse_sps(&sps_rbsp(&SpsSpec {
        log2_max_frame_num_minus4: 3,
        scaling_lists: Some(lists),
        ..Default::default()
    }))
    .unwrap();
    assert!(sps.seq_scaling_matrix_present_flag);
    assert_eq!(sps.log2_max_frame_num_minus4, 3);
}

#[test]
fn sps_delta_scale_out_of_range_is_rejected() {
    for d in [-129i64, 128, i32::MAX as i64, -(i32::MAX as i64)] {
        let mut lists = vec![None; 8];
        lists[2] = Some(vec![d]);
        let r = parse_sps(&sps_rbsp(&SpsSpec {
            scaling_lists: Some(lists),
            ..Default::default()
        }));
        assert!(
            is_invalid_sps(&r) && rejects_delta(&r, d),
            "delta {d}: {r:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// #837: SPS scaling list length depends on the list index
// ---------------------------------------------------------------------------

fn sps_with_lists(lists: Vec<Option<Vec<i64>>>, yuv444: bool) -> Result<bitvue_avc::Sps, AvcError> {
    parse_sps(&sps_rbsp(&SpsSpec {
        log2_max_frame_num_minus4: 7,
        log2_max_poc_lsb_minus4: 9,
        scaling_lists: Some(lists),
        yuv444,
        ..Default::default()
    }))
}

fn assert_aligned(r: Result<bitvue_avc::Sps, AvcError>, what: &str) {
    let sps = r.unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(sps.seq_scaling_matrix_present_flag, "{what}");
    assert_eq!(sps.log2_max_frame_num_minus4, 7, "{what}");
    assert_eq!(sps.log2_max_pic_order_cnt_lsb_minus4, 9, "{what}");
    assert_eq!(sps.max_num_ref_frames, 1, "{what}");
    assert_eq!(sps.pic_width_in_mbs_minus1, 1, "{what}");
    assert_eq!(sps.pic_height_in_map_units_minus1, 1, "{what}");
}

#[test]
fn sps_full_4x4_list_of_sixteen_deltas_parses() {
    // The #837 reproduction: 16 deltas of 1 never reach next_scale == 0, so all 16 are coded.
    let mut lists = vec![None; 8];
    lists[0] = Some(consumed(&[1], 16));
    assert_aligned(sps_with_lists(lists, false), "list 0 full");
}

#[test]
fn sps_every_list_written_to_full_length() {
    for (yuv444, n) in [(false, 8), (true, 12)] {
        let lists: Vec<_> = (0..n)
            .map(|i| Some(consumed(&[1, -1, 2], list_size(i))))
            .collect();
        for (i, l) in lists.iter().enumerate() {
            assert_eq!(l.as_ref().unwrap().len(), list_size(i), "no early stop");
        }
        assert_aligned(sps_with_lists(lists, yuv444), &format!("444={yuv444} full"));
    }
}

#[test]
fn sps_each_single_full_list_keeps_alignment() {
    // One list at a time pins the size of every index separately.
    for (yuv444, n) in [(false, 8), (true, 12)] {
        for i in 0..n {
            let mut lists = vec![None; n];
            lists[i] = Some(consumed(&[3], list_size(i)));
            assert_aligned(
                sps_with_lists(lists, yuv444),
                &format!("444={yuv444} list {i}"),
            );
        }
    }
}

#[test]
fn sps_lists_ending_early_keep_alignment() {
    for (yuv444, n) in [(false, 8), (true, 12)] {
        let lists: Vec<_> = (0..n)
            .map(|i| Some(terminator(&[(i as i64) + 1, 5])))
            .collect();
        assert_aligned(
            sps_with_lists(lists, yuv444),
            &format!("444={yuv444} early"),
        );
        // next_scale = 0 on the very first delta: useDefaultScalingMatrixFlag.
        let lists = vec![Some(vec![-8]); n];
        assert_aligned(
            sps_with_lists(lists, yuv444),
            &format!("444={yuv444} default"),
        );
    }
}

#[test]
fn sps_fall_back_lists_read_no_deltas() {
    for (yuv444, n) in [(false, 8), (true, 12)] {
        assert_aligned(
            sps_with_lists(vec![None; n], yuv444),
            &format!("444={yuv444} none"),
        );
    }
}

#[test]
fn sps_full_4x4_list_has_exactly_sixteen_entries() {
    // One delta too many or too few desyncs everything after the list.
    for len in [15, 17] {
        let mut lists = vec![None; 8];
        lists[0] = Some(consumed(&[1], len));
        let r = sps_with_lists(lists, false);
        assert!(
            r.as_ref().map_or(true, |s| s.log2_max_frame_num_minus4 != 7
                || s.log2_max_pic_order_cnt_lsb_minus4 != 9
                || s.pic_width_in_mbs_minus1 != 1),
            "len {len} parsed as aligned: {r:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// #839: more_rbsp_data
// ---------------------------------------------------------------------------

#[test]
fn pps_minimal_input_from_proptest_does_not_panic() {
    // Shrunk proptest input: more_rbsp_data was called on a byte boundary of the last byte.
    let _ = parse_pps(&[56, 64, 152, 131, 32, 0, 0, 0, 0, 0, 1]);
}

#[test]
fn pps_tail_fields_read_when_past_half_of_the_payload() {
    // 2-byte core + 2-byte tail: the reader is at absolute byte 2 with 2 bytes left, which the
    // old absolute-vs-relative comparison took as "no more data", dropping the tail fields.
    let lists = vec![None; 8];
    let data = pps_rbsp(Some(&lists), true, 3);
    assert_eq!(data.len(), 4, "{data:02x?}");
    let pps = parse_pps(&data).unwrap();
    assert!(pps.transform_8x8_mode_flag);
    assert!(pps.pic_scaling_matrix_present_flag);
    assert_eq!(pps.second_chroma_qp_index_offset, 3);
}

#[test]
fn pps_without_tail_keeps_defaults() {
    // Core syntax ends exactly on a byte boundary, followed by the 0x80 stop byte.
    let data = pps_rbsp(None, false, 0);
    assert_eq!(*data.last().unwrap(), 0x80);
    let pps = parse_pps(&data).unwrap();
    assert!(!pps.transform_8x8_mode_flag);
    assert_eq!(
        pps.second_chroma_qp_index_offset,
        pps.chroma_qp_index_offset
    );
    // Same with trailing zero bytes (cabac_zero_word-like padding).
    let mut padded = data.clone();
    padded.extend([0, 0]);
    assert!(!parse_pps(&padded).unwrap().transform_8x8_mode_flag);
}

// ---------------------------------------------------------------------------
// #838: PPS QP fields and SliceQPY
// ---------------------------------------------------------------------------

const SE_MAX: i64 = i32::MAX as i64;

fn pps_qp(qp: [i64; 3], second: Option<i64>) -> Result<bitvue_avc::Pps, AvcError> {
    parse_pps(&pps_rbsp_qp(qp, second.map(|c| (&[][..], false, c))))
}

fn rejects_field<T>(r: &Result<T, AvcError>, field: &str, v: i64) -> bool {
    let needle = format!("{field} {v} ");
    matches!(r, Err(AvcError::InvalidPps(m)) if m.starts_with(&needle))
}

#[test]
fn pps_qp_fields_accept_spec_bounds() {
    for qp in [[-62, -26, -12], [25, 25, 12], [0, 0, 0]] {
        for second in [None, Some(-12), Some(12)] {
            let pps = pps_qp(qp, second).unwrap_or_else(|e| panic!("{qp:?} {second:?}: {e}"));
            assert_eq!(pps.pic_init_qp_minus26 as i64, qp[0]);
            assert_eq!(pps.pic_init_qs_minus26 as i64, qp[1]);
            assert_eq!(pps.chroma_qp_index_offset as i64, qp[2]);
            assert_eq!(
                pps.second_chroma_qp_index_offset as i64,
                second.unwrap_or(qp[2])
            );
            assert_eq!(pps.initial_qp() as i64, 26 + qp[0]);
        }
    }
}

#[test]
fn pps_qp_fields_out_of_range_are_rejected() {
    let cases: [(&str, usize, [i64; 2]); 3] = [
        ("pic_init_qp_minus26", 0, [-63, 26]),
        ("pic_init_qs_minus26", 1, [-27, 26]),
        ("chroma_qp_index_offset", 2, [-13, 13]),
    ];
    for (field, idx, bounds) in cases {
        for v in bounds.into_iter().chain([SE_MAX, -SE_MAX]) {
            let mut qp = [0; 3];
            qp[idx] = v;
            let r = pps_qp(qp, None);
            assert!(rejects_field(&r, field, v), "{field} {v}: {r:?}");
        }
    }
    for v in [-13, 13, SE_MAX, -SE_MAX] {
        let r = pps_qp([0; 3], Some(v));
        assert!(
            rejects_field(&r, "second_chroma_qp_index_offset", v),
            "second {v}: {r:?}"
        );
    }
}

fn slice_qp(
    bit_depth_luma_minus8: u64,
    pic_init_qp_minus26: i64,
    delta: i64,
) -> Result<i32, AvcError> {
    let sps = parse_sps(&sps_rbsp(&SpsSpec {
        bit_depth_luma_minus8,
        ..Default::default()
    }))
    .unwrap();
    let pps = parse_pps(&pps_rbsp_qp([pic_init_qp_minus26, 0, 0], None)).unwrap();
    let sps_map = HashMap::from([(0u8, sps)]);
    let pps_map = HashMap::from([(0u8, pps.clone())]);
    let rbsp = slice_rbsp_qp(false, 4, 1, Some((4, 2)), delta);
    parse_slice_header(&rbsp, &sps_map, &pps_map, NalUnitType::NonIdrSlice, 0).map(|h| h.qp(&pps))
}

#[test]
fn slice_qp_bounds_follow_bit_depth() {
    // (bit_depth_luma_minus8, pic_init_qp_minus26, lowest valid delta, highest valid delta)
    for (bd, init, lo, hi) in [
        (0u64, 0i64, -26i64, 25i64),
        (2, 0, -38, 25),
        (6, -62, 0, 87),
        (0, 25, -51, 0),
    ] {
        let min_qp = -6 * bd as i64;
        assert_eq!(
            slice_qp(bd, init, lo).unwrap() as i64,
            min_qp,
            "bd {bd} init {init} lo"
        );
        assert_eq!(
            slice_qp(bd, init, hi).unwrap(),
            51,
            "bd {bd} init {init} hi"
        );
        for d in [lo - 1, hi + 1, SE_MAX, -SE_MAX] {
            let r = slice_qp(bd, init, d);
            assert!(
                matches!(&r, Err(AvcError::InvalidSliceHeader(m)) if m.starts_with(&format!("slice_qp_delta {d} "))),
                "bd {bd} init {init} delta {d}: {r:?}"
            );
        }
    }
}

#[test]
fn qp_helpers_saturate_on_hand_built_values() {
    let mut pps = parse_pps(&pps_rbsp(None, false, 0)).unwrap();
    pps.pic_init_qp_minus26 = i32::MAX;
    assert_eq!(pps.initial_qp(), i32::MAX);
    pps.pic_init_qp_minus26 = i32::MIN;
    assert_eq!(pps.initial_qp(), i32::MIN + 26);

    let sps_map = HashMap::from([(0u8, parse_sps(&sps_rbsp(&SpsSpec::default())).unwrap())]);
    let ok_pps = parse_pps(&pps_rbsp(None, false, 0)).unwrap();
    let pps_map = HashMap::from([(0u8, ok_pps.clone())]);
    let rbsp = slice_rbsp_qp(false, 4, 1, Some((4, 2)), 0);
    let mut h = parse_slice_header(&rbsp, &sps_map, &pps_map, NalUnitType::NonIdrSlice, 0).unwrap();
    h.slice_qp_delta = i32::MAX;
    assert_eq!(h.qp(&ok_pps), i32::MAX);
    h.slice_qp_delta = i32::MIN;
    pps.pic_init_qp_minus26 = -26;
    assert_eq!(h.qp(&pps), i32::MIN);
}

#[test]
fn slice_check_does_not_overflow_with_hand_built_pps() {
    let sps_map = HashMap::from([(0u8, parse_sps(&sps_rbsp(&SpsSpec::default())).unwrap())]);
    let mut pps = parse_pps(&pps_rbsp(None, false, 0)).unwrap();
    pps.pic_init_qp_minus26 = i32::MAX;
    let pps_map = HashMap::from([(0u8, pps)]);
    let rbsp = slice_rbsp_qp(false, 4, 1, Some((4, 2)), SE_MAX);
    let r = parse_slice_header(&rbsp, &sps_map, &pps_map, NalUnitType::NonIdrSlice, 0);
    assert!(matches!(r, Err(AvcError::InvalidSliceHeader(_))), "{r:?}");
}

// ---------------------------------------------------------------------------
// Existing clips: the new checks must not drop any real parameter set
// ---------------------------------------------------------------------------

#[test]
fn existing_clips_keep_every_parameter_set() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    for name in ["avc_test.h264", "sample_h264.264"] {
        let Ok(data) = std::fs::read(root.join(name)) else {
            continue;
        };
        let nals = parse_nal_units(&data).unwrap();
        let mut seen = 0;
        for nal in &nals {
            match nal.header.nal_unit_type {
                NalUnitType::Sps => {
                    let sps = parse_sps(&nal.payload).unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert!(sps.log2_max_frame_num_minus4 <= 12);
                    seen += 1;
                }
                NalUnitType::Pps => {
                    parse_pps(&nal.payload).unwrap_or_else(|e| panic!("{name}: {e}"));
                    seen += 1;
                }
                _ => {}
            }
        }
        assert!(seen >= 2, "{name}: no parameter sets found");
        assert!(!parse_avc(&data).unwrap().slices.is_empty(), "{name}");
    }
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Arbitrary bytes never panic, and any SPS accepted has both log2 fields in range.
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..64)) {
        if let Ok(sps) = parse_sps(&data) {
            prop_assert!(sps.log2_max_frame_num_minus4 <= 12);
            prop_assert!(sps.log2_max_pic_order_cnt_lsb_minus4 <= 12);
        }
        let _ = parse_pps(&data);
    }

    /// more_rbsp_data at every position of arbitrary bytes agrees with the stop-bit model (#839).
    #[test]
    fn more_rbsp_data_matches_model(data in proptest::collection::vec(any::<u8>(), 0..12), pos in 0usize..=96) {
        let pos = pos.min(data.len() * 8);
        let mut r = bitvue_avc::BitReader::new(&data);
        r.skip_bits(pos).unwrap();
        let last_one = (0..data.len() * 8).rev().find(|&i| data[i / 8] & (0x80 >> (i % 8)) != 0);
        prop_assert_eq!(r.more_rbsp_data(), last_one.is_some_and(|i| i > pos));
    }

    /// Arbitrary stream bodies behind a valid start code: parse_avc (SPS -> slice -> POC) never panics.
    #[test]
    fn arbitrary_streams_never_panic(
        sps in proptest::collection::vec(any::<u8>(), 1..24),
        slice in proptest::collection::vec(any::<u8>(), 1..24),
    ) {
        let mut data = annexb_nal(0x67, &sps);
        data.extend(annexb_nal(0x68, &pps_rbsp(None, false, 0)));
        data.extend(annexb_nal(0x01, &slice));
        let _ = parse_avc(&data);
    }

    /// Valid log2 values round-trip and the following fields stay aligned.
    #[test]
    fn log2_fields_round_trip(frame in 0u64..=12, lsb in 0u64..=12, poc_type in 0u64..=2) {
        let sps = parse_sps(&sps_rbsp(&SpsSpec {
            log2_max_frame_num_minus4: frame,
            poc_type,
            log2_max_poc_lsb_minus4: lsb,
            ..Default::default()
        })).unwrap();
        prop_assert_eq!(sps.log2_max_frame_num_minus4 as u64, frame);
        prop_assert_eq!(sps.log2_max_pic_order_cnt_lsb_minus4 as u64, if poc_type == 0 { lsb } else { 0 });
        prop_assert_eq!(sps.pic_width_in_mbs_minus1, 1);
    }

    /// Out-of-range log2 values are always errors, never wrapped.
    #[test]
    fn log2_fields_out_of_range_rejected(v in 13u64..=(u32::MAX as u64 - 1), which in any::<bool>()) {
        let spec = if which {
            SpsSpec { log2_max_frame_num_minus4: v, ..Default::default() }
        } else {
            SpsSpec { log2_max_poc_lsb_minus4: v, ..Default::default() }
        };
        prop_assert!(is_invalid_sps(&parse_sps(&sps_rbsp(&spec))));
    }

    /// In-range PPS deltas parse and leave the reader on second_chroma_qp_index_offset.
    #[test]
    fn pps_scaling_list_round_trip(
        deltas in proptest::collection::vec(-128i64..=127, 1..64),
        cqp in -12i64..=12,
        transform_8x8 in any::<bool>(),
    ) {
        let n = if transform_8x8 { 8 } else { 6 };
        let lists: Vec<_> = (0..n)
            .map(|i| (i % 2 == 0).then(|| consumed(&deltas[i % deltas.len()..], if i < 6 { 16 } else { 64 })))
            .collect();
        let pps = parse_pps(&pps_rbsp(Some(&lists), transform_8x8, cqp)).unwrap();
        prop_assert_eq!(pps.transform_8x8_mode_flag, transform_8x8);
        prop_assert_eq!(pps.second_chroma_qp_index_offset as i64, cqp);
    }

    /// Any out-of-range delta, wherever it appears in a PPS list, is an InvalidPps error.
    #[test]
    fn pps_scaling_list_out_of_range_rejected(
        prefix in proptest::collection::vec(-128i64..=127, 0..15),
        bad in prop_oneof![(-(i32::MAX as i64))..=-129, 128i64..=(i32::MAX as i64)],
    ) {
        let mut deltas = nonzero_prefix(&prefix);
        deltas.push(bad);
        prop_assert!(is_invalid_pps(&parse_pps(&pps_one_list(deltas))));
    }

    /// PPS QP fields over the full se(v) range: accepted exactly when inside the spec range.
    #[test]
    fn pps_qp_fields_match_spec_ranges(
        v in prop_oneof![3 => -80i64..=80, 1 => -SE_MAX..=SE_MAX],
        idx in 0usize..4,
    ) {
        let (lo, hi) = [(-62, 25), (-26, 25), (-12, 12), (-12, 12)][idx];
        let mut qp = [0; 3];
        let second = if idx == 3 { Some(v) } else { qp[idx] = v; None };
        let r = pps_qp(qp, second);
        prop_assert_eq!(r.is_ok(), (lo..=hi).contains(&v), "{:?}", r);
    }

    /// Model check over the full se(v) range: a PPS list is rejected exactly when a delta the
    /// parser reads falls outside -128..=127, and otherwise parses with the reader still aligned.
    #[test]
    fn pps_scaling_list_matches_model(
        deltas in proptest::collection::vec(
            prop_oneof![4 => -128i64..=127, 1 => -(i32::MAX as i64)..=(i32::MAX as i64)],
            1..20,
        ),
    ) {
        let (mut last, mut next) = (8i64, 8i64);
        let mut read = Vec::new();
        let mut bad = false;
        for &d in deltas.iter().take(16) {
            if next == 0 {
                break;
            }
            read.push(d);
            if !(-128..=127).contains(&d) {
                bad = true;
                break;
            }
            next = (last + d + 256) % 256;
            if next != 0 {
                last = next;
            }
        }
        // Too few deltas for a 16-entry list that never reached next_scale == 0: pad with zeros.
        let pad = if !bad && next != 0 { 16 - read.len() } else { 0 };
        read.extend(std::iter::repeat_n(0, pad));
        let r = parse_pps(&pps_one_list(read));
        if bad {
            prop_assert!(is_invalid_pps(&r), "{:?}", r);
        } else {
            prop_assert_eq!(r.unwrap().second_chroma_qp_index_offset, 5);
        }
    }

    /// In-range SPS deltas parse and keep later fields aligned. Each list is absent, written to its
    /// full length (16 or 64), or ended early by next_scale = 0.
    #[test]
    fn sps_scaling_list_round_trip(
        deltas in proptest::collection::vec(-128i64..=127, 1..12),
        kinds in proptest::collection::vec(0u8..3, 12),
        yuv444 in any::<bool>(),
        frame in 0u64..=12,
    ) {
        let n = if yuv444 { 12 } else { 8 };
        let lists: Vec<_> = (0..n)
            .map(|i| match kinds[i] {
                0 => None,
                1 => Some(consumed(&deltas[i % deltas.len()..], list_size(i))),
                _ => Some(terminator(&deltas[i % deltas.len()..])),
            })
            .collect();
        let sps = parse_sps(&sps_rbsp(&SpsSpec {
            log2_max_frame_num_minus4: frame,
            scaling_lists: Some(lists),
            yuv444,
            ..Default::default()
        })).unwrap();
        prop_assert_eq!(sps.log2_max_frame_num_minus4 as u64, frame);
        prop_assert_eq!(sps.pic_width_in_mbs_minus1, 1);
    }
}

// ---------------------------------------------------------------------------
// Slice group map (7.3.2.2): every map type is read to its end, so the fields after it line up
// ---------------------------------------------------------------------------

/// A PPS with two slice groups and `map` written after slice_group_map_type, then
/// num_ref_idx_l0_default_active_minus1 5, pic_init_qp_minus26 -3 and the flags all set.
/// Writes the slice group map syntax after slice_group_map_type.
type MapWriter = fn(&mut BitWriter);

fn pps_with_slice_group_map(map_type: u64, map: MapWriter) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(false).ue(1).ue(map_type);
    map(&mut w);
    w.ue(5).ue(2).flag(true).u(2, 1); // ref idx defaults, weights
    w.se(-3).se(0).se(0);
    w.flag(true).flag(true).flag(true); // deblock ctrl, constrained intra, redundant
    w.finish()
}

#[test]
fn pps_slice_group_maps_keep_later_fields_aligned() {
    let maps: [(u64, MapWriter); 5] = [
        // run_length_minus1 for each of the 2 groups
        (0, |w| {
            w.ue(3).ue(4);
        }),
        (1, |_| {}),
        // top_left, bottom_right for the 1 foreground group
        (2, |w| {
            w.ue(0).ue(2);
        }),
        // slice_group_change_direction_flag, slice_group_change_rate_minus1
        (4, |w| {
            w.flag(true).ue(6);
        }),
        // pic_size_in_map_units_minus1 3, then 4 slice_group_id of Ceil(Log2(2)) = 1 bit
        (6, |w| {
            w.ue(3).u(4, 0b1010);
        }),
    ];
    for (map_type, map) in maps {
        let pps = parse_pps(&pps_with_slice_group_map(map_type, map)).unwrap();
        assert_eq!(pps.slice_group_map_type, map_type as u32, "type {map_type}");
        assert_eq!(
            pps.num_ref_idx_l0_default_active_minus1, 5,
            "type {map_type}"
        );
        assert_eq!(
            pps.num_ref_idx_l1_default_active_minus1, 2,
            "type {map_type}"
        );
        assert_eq!(pps.weighted_bipred_idc, 1, "type {map_type}");
        assert_eq!(pps.pic_init_qp_minus26, -3, "type {map_type}");
        assert!(pps.redundant_pic_cnt_present_flag, "type {map_type}");
    }
}

bitvue_test_alloc::install!();
