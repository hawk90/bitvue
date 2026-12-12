//! Range checks on SPS/PPS syntax elements that later feed shifts and additions (#811).
//!
//! - `log2_max_frame_num_minus4`, `log2_max_pic_order_cnt_lsb_minus4`: 0..=12 (7.4.2.1.1).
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
    let high = spec.scaling_lists.is_some();
    w.u(8, if high { 100 } else { 66 }).u(8, 0).u(8, 30).ue(0);
    if let Some(lists) = &spec.scaling_lists {
        w.ue(1).ue(0).ue(0).flag(false).flag(true); // 4:2:0, 8-bit, matrix present
        write_lists(&mut w, lists);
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
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(false).ue(0); // ids, CAVLC, no bottom poc, 1 slice group
    w.ue(0).ue(0).flag(false).u(2, 0); // ref idx, weights
    w.se(0).se(0).se(0); // qp, qs, chroma qp offset
    w.flag(false).flag(false).flag(false); // deblock ctrl, constrained intra, redundant
    if let Some(lists) = lists {
        w.flag(transform_8x8).flag(true);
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
    let mut w = BitWriter::default();
    w.ue(0).ue(7).ue(0).u(frame_num_bits, frame_num);
    if idr {
        w.ue(0);
    }
    if let Some((n, v)) = poc_bits {
        w.u(n, v);
    }
    w.se(0); // slice_qp_delta
    w.finish()
}

fn is_invalid_sps(r: &Result<bitvue_avc::Sps, AvcError>) -> bool {
    matches!(r, Err(AvcError::InvalidSps(_)))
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

}

bitvue_test_alloc::install!();
