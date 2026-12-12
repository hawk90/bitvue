//! Range checks on SPS syntax elements that later feed shifts and additions (#810).
//!
//! - `log2_max_pic_order_cnt_lsb_minus4`: 0..=12 (7.4.3.2.1).
//! - `CtbLog2SizeY` = `log2_min_luma_coding_block_size_minus3` + 3 +
//!   `log2_diff_max_min_luma_coding_block_size`: 4..=6.
//! - `MinTbLog2SizeY` < `MinCbLog2SizeY`, `MaxTbLog2SizeY` <= Min(`CtbLog2SizeY`, 5).
//! - `bit_depth_luma_minus8`, `bit_depth_chroma_minus8`: 0..=8.
//!
//! Streams are built bit by bit so every test controls exactly which value reaches the parser.

use bitvue_hevc::{parse_hevc, parse_sps, HevcError, Sps};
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

/// Insert emulation prevention bytes and prepend a start code and the 2-byte NAL header.
fn annexb_nal(nal_type: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, nal_type << 1, 1];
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

#[derive(Clone)]
struct SpsSpec {
    bit_depth_luma_minus8: u64,
    bit_depth_chroma_minus8: u64,
    log2_max_poc_lsb_minus4: u64,
    min_cb_minus3: u64,
    diff_max_min_cb: u64,
    min_tb_minus2: u64,
    diff_max_min_tb: u64,
    /// Some(n): long_term_ref_pics_present_flag with n lt_ref_pic_poc_lsb_sps entries.
    long_term: Option<u64>,
}

impl Default for SpsSpec {
    /// 8-bit 4:2:0, MaxPocLsb 2^8, MinCb 8, CTB 64, MinTb 4, MaxTb 32.
    fn default() -> Self {
        Self {
            bit_depth_luma_minus8: 0,
            bit_depth_chroma_minus8: 0,
            log2_max_poc_lsb_minus4: 4,
            min_cb_minus3: 0,
            diff_max_min_cb: 3,
            min_tb_minus2: 0,
            diff_max_min_tb: 3,
            long_term: None,
        }
    }
}

fn sps_rbsp(s: &SpsSpec) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).u(3, 0).flag(true); // vps id, max_sub_layers_minus1, temporal_id_nesting
                                  // profile_tier_level(1, 0): space/tier/idc, compat flags, 4 source flags, 44 reserved, level
    w.u(2, 0)
        .flag(false)
        .u(5, 1)
        .u(32, 0x6000_0000)
        .u(4, 0b1001);
    w.u(44, 0).u(8, 93);
    w.ue(0).ue(1); // sps id, 4:2:0
    w.ue(64).ue(64).flag(false); // 64x64, no conformance window
    w.ue(s.bit_depth_luma_minus8).ue(s.bit_depth_chroma_minus8);
    w.ue(s.log2_max_poc_lsb_minus4);
    w.flag(true).ue(0).ue(0).ue(0); // sub-layer ordering info for layer 0
    w.ue(s.min_cb_minus3).ue(s.diff_max_min_cb);
    w.ue(s.min_tb_minus2).ue(s.diff_max_min_tb);
    w.ue(0).ue(0); // max_transform_hierarchy_depth inter/intra
    w.flag(false).flag(false).flag(false).flag(false); // scaling list, amp, sao, pcm
    w.ue(0); // num_short_term_ref_pic_sets
    match s.long_term {
        Some(n) => {
            w.flag(true).ue(n);
            for _ in 0..n {
                // lt_ref_pic_poc_lsb_sps u(v) with v = log2_max_poc_lsb_minus4 + 4 (capped for
                // the writer; out-of-range values must be rejected before this is read)
                w.u((s.log2_max_poc_lsb_minus4 + 4).min(32) as u32, 0)
                    .flag(true);
            }
        }
        None => {
            w.flag(false);
        }
    }
    w.flag(false).flag(false).flag(false); // temporal mvp, strong intra smoothing, vui
    w.flag(false); // sps_extension_present_flag
    w.finish()
}

fn pps_rbsp() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0); // pps id, sps id
    w.flag(false).flag(false).u(3, 0); // dependent slices, output flag, extra bits
    w.flag(false).flag(false); // sign data hiding, cabac init present
    w.ue(0).ue(0); // num_ref_idx defaults
    w.ue(0); // init_qp_minus26 = se(0)
    w.flag(false).flag(false).flag(false); // constrained intra, transform skip, cu qp delta
    w.ue(0).ue(0); // cb/cr qp offset = se(0)
    for _ in 0..7 {
        // slice chroma qp offsets, weighted pred/bipred, transquant bypass, tiles, entropy sync,
        // loop filter across slices
        w.flag(false);
    }
    w.flag(false).flag(false).flag(false); // deblocking control, scaling list, lists mod
    w.ue(0).flag(false).flag(false); // parallel merge level, header ext, pps ext
    w.finish()
}

/// TRAIL_R I slice (non-IDR, so POC LSB is read and unwrapped).
fn trail_slice_rbsp(poc_bits: u32, poc_lsb: u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.flag(true).ue(0).ue(2); // first slice, pps id, slice_type I
    w.u(poc_bits, poc_lsb);
    w.flag(false); // short_term_ref_pic_set_sps_flag
    w.ue(0).ue(0); // st_ref_pic_set(0): no negative, no positive pictures
    w.ue(0); // slice_qp_delta = se(0)
    w.finish()
}

fn stream(spec: &SpsSpec, poc_bits: u32, poc_lsb: u64) -> Vec<u8> {
    let mut out = annexb_nal(33, &sps_rbsp(spec));
    out.extend(annexb_nal(34, &pps_rbsp()));
    out.extend(annexb_nal(1, &trail_slice_rbsp(poc_bits, poc_lsb)));
    out
}

fn sps(spec: &SpsSpec) -> Result<Sps, HevcError> {
    parse_sps(&sps_rbsp(spec))
}

/// The error names the field and the offending value, so a parse that fails for an unrelated
/// reason (EOF, a different field) does not count as the range check firing.
fn rejects_field(r: &Result<Sps, HevcError>, field: &str, v: u64) -> bool {
    match r {
        Err(HevcError::InvalidData(msg)) => {
            msg.contains(field)
                && msg
                    .split(|c: char| !c.is_ascii_digit())
                    .any(|t| t == v.to_string())
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// log2_max_pic_order_cnt_lsb_minus4
// ---------------------------------------------------------------------------

#[test]
fn poc_lsb_accepts_spec_bounds() {
    for v in [0, 1, 11, 12] {
        let spec = SpsSpec {
            log2_max_poc_lsb_minus4: v,
            ..SpsSpec::default()
        };
        let s = sps(&spec).unwrap_or_else(|e| panic!("log2 {v}: {e}"));
        assert_eq!(s.log2_max_pic_order_cnt_lsb_minus4 as u64, v);
        assert_eq!(s.max_poc_lsb(), 1u32 << (v + 4));
    }
}

#[test]
fn poc_lsb_out_of_range_is_rejected() {
    // 13: first value past the spec; 27/28: MaxPocLsb i32::MIN / shift overflow; 252: u8 `+ 4`
    // overflow; 256: truncated to 0 by `as u8`; u32::MAX - 1: largest ue(v) the reader returns.
    for v in [13, 27, 28, 252, 256, 260, u32::MAX as u64 - 1] {
        let spec = SpsSpec {
            log2_max_poc_lsb_minus4: v,
            ..SpsSpec::default()
        };
        let r = sps(&spec);
        assert!(
            rejects_field(&r, "log2_max_pic_order_cnt_lsb_minus4", v),
            "log2 {v}: {:?}",
            r.map(|s| s.log2_max_pic_order_cnt_lsb_minus4)
        );
    }
}

#[test]
fn poc_lsb_out_of_range_with_long_term_refs_is_rejected() {
    // lt_ref_pic_poc_lsb_sps is read with `log2 + 4` bits right inside parse_sps.
    for v in [13, 252] {
        let spec = SpsSpec {
            log2_max_poc_lsb_minus4: v,
            long_term: Some(1),
            ..SpsSpec::default()
        };
        assert!(rejects_field(
            &sps(&spec),
            "log2_max_pic_order_cnt_lsb_minus4",
            v
        ));
    }
}

#[test]
fn poc_lsb_at_max_with_long_term_refs_parses() {
    let spec = SpsSpec {
        log2_max_poc_lsb_minus4: 12,
        long_term: Some(2),
        ..SpsSpec::default()
    };
    let s = sps(&spec).unwrap();
    assert_eq!(s.num_long_term_ref_pics_sps, 2);
    // Alignment: the flags after the long-term loop are read correctly.
    assert!(!s.sps_temporal_mvp_enabled_flag);
    assert!(!s.vui_parameters_present_flag);
}

#[test]
fn stream_poc_uses_max_lsb_at_upper_bound() {
    // log2 12 -> 16-bit LSB, the largest MaxPicOrderCntLsb (2^16).
    let spec = SpsSpec {
        log2_max_poc_lsb_minus4: 12,
        ..SpsSpec::default()
    };
    let s = parse_hevc(&stream(&spec, 16, 0xFFFF)).unwrap();
    assert_eq!(s.slices.len(), 1);
    assert_eq!(s.slices[0].header.slice_pic_order_cnt_lsb, 0xFFFF);
    // prev = 0, lsb - prev > MaxPocLsb/2 -> msb = -2^16.
    assert_eq!(s.slices[0].poc, 0xFFFF - (1 << 16));
}

#[test]
fn stream_with_oversized_poc_lsb_does_not_panic() {
    // 27 made MaxPicOrderCntLsb i32::MIN and 28 shifted 1i32 by 32 (lib.rs, frames.rs).
    for v in [13u64, 27, 28] {
        let spec = SpsSpec {
            log2_max_poc_lsb_minus4: v,
            ..SpsSpec::default()
        };
        let data = stream(&spec, (v + 4).min(32) as u32, 5);
        let s = parse_hevc(&data).unwrap();
        assert!(s.sps_map.is_empty(), "log2 {v}: SPS must be rejected");
        assert!(s.slices.is_empty(), "log2 {v}: slice without SPS");
        let _ = bitvue_hevc::extract_annex_b_frames(&data);
    }
}

// ---------------------------------------------------------------------------
// CTB / coding block size
// ---------------------------------------------------------------------------

#[test]
fn ctb_log2_accepts_4_to_6() {
    // (min_cb_minus3, diff) -> CtbLog2SizeY; MaxTb kept <= min(Ctb, 5) and > MinTb.
    for (min_cb, diff, ctb) in [
        (0, 1, 4),
        (1, 0, 4),
        (0, 2, 5),
        (2, 0, 5),
        (0, 3, 6),
        (3, 0, 6),
    ] {
        let spec = SpsSpec {
            min_cb_minus3: min_cb,
            diff_max_min_cb: diff,
            diff_max_min_tb: 1,
            ..SpsSpec::default()
        };
        let s = sps(&spec).unwrap_or_else(|e| panic!("({min_cb},{diff}): {e}"));
        assert_eq!(s.ctb_size(), 1 << ctb);
        assert_eq!(s.min_cb_size(), 1 << (min_cb + 3));
    }
}

#[test]
fn ctb_log2_outside_4_to_6_is_rejected() {
    // CtbLog2SizeY 3 (8x8 CTB), 7, and values that overflowed `ctb_size()`.
    for (min_cb, diff, ctb) in [
        (0u64, 0u64, 3u64),
        (0, 4, 7),
        (4, 0, 7),
        (1, 3, 7),
        (0, 29, 32),
        (29, 0, 32),
        (0, 253, 256),
        (256, 0, 259),
        (u32::MAX as u64 - 1, 0, u32::MAX as u64 + 2),
    ] {
        let spec = SpsSpec {
            min_cb_minus3: min_cb,
            diff_max_min_cb: diff,
            diff_max_min_tb: 1,
            ..SpsSpec::default()
        };
        let r = sps(&spec);
        assert!(
            rejects_field(&r, "CtbLog2SizeY", ctb),
            "({min_cb},{diff}): {:?}",
            r.as_ref().map(|s| (
                s.log2_min_luma_coding_block_size_minus3,
                s.log2_diff_max_min_luma_coding_block_size
            ))
        );
    }
}

// ---------------------------------------------------------------------------
// Transform block size
// ---------------------------------------------------------------------------

#[test]
fn transform_sizes_accept_spec_bounds() {
    // MinCb 8 / CTB 64: MinTb 4 (only value below MinCb), MaxTb up to 32.
    for diff_tb in [0, 3] {
        let spec = SpsSpec {
            diff_max_min_tb: diff_tb,
            ..SpsSpec::default()
        };
        sps(&spec).unwrap_or_else(|e| panic!("diff_tb {diff_tb}: {e}"));
    }
    // MinCb 32 / CTB 32: MinTb up to 16, MaxTb 32.
    let spec = SpsSpec {
        min_cb_minus3: 2,
        diff_max_min_cb: 0,
        min_tb_minus2: 2,
        diff_max_min_tb: 1,
        ..SpsSpec::default()
    };
    sps(&spec).unwrap();
    // CTB 16: MaxTb = CtbLog2SizeY = 4.
    let spec = SpsSpec {
        min_cb_minus3: 0,
        diff_max_min_cb: 1,
        min_tb_minus2: 0,
        diff_max_min_tb: 2,
        ..SpsSpec::default()
    };
    sps(&spec).unwrap();
}

#[test]
fn min_tb_not_below_min_cb_is_rejected() {
    // MinCb 8: MinTb 8 (= MinCb) and absurd values.
    for (v, min_tb_log2) in [
        (1u64, 3u64),
        (2, 4),
        (254, 256),
        (u32::MAX as u64 - 1, u32::MAX as u64 + 1),
    ] {
        let spec = SpsSpec {
            min_tb_minus2: v,
            diff_max_min_tb: 0,
            ..SpsSpec::default()
        };
        let r = sps(&spec);
        assert!(
            rejects_field(&r, "MinTbLog2SizeY", min_tb_log2),
            "min_tb {v}: {:?}",
            r.is_ok()
        );
    }
}

#[test]
fn max_tb_above_min_ctb_5_is_rejected() {
    // CTB 64: MaxTb 64 (6) exceeds 5. CTB 16: MaxTb 32 (5) exceeds CtbLog2SizeY 4.
    let r = sps(&SpsSpec {
        diff_max_min_tb: 4,
        ..SpsSpec::default()
    });
    assert!(rejects_field(&r, "MaxTbLog2SizeY", 6));
    let r = sps(&SpsSpec {
        diff_max_min_cb: 1,
        diff_max_min_tb: 3,
        ..SpsSpec::default()
    });
    assert!(rejects_field(&r, "MaxTbLog2SizeY", 5));
    let r = sps(&SpsSpec {
        diff_max_min_tb: 254,
        ..SpsSpec::default()
    });
    assert!(rejects_field(&r, "MaxTbLog2SizeY", 256));
}

// ---------------------------------------------------------------------------
// Bit depth
// ---------------------------------------------------------------------------

#[test]
fn bit_depth_accepts_0_to_8() {
    for v in [0, 1, 7, 8] {
        let s = sps(&SpsSpec {
            bit_depth_luma_minus8: v,
            bit_depth_chroma_minus8: 8 - v,
            ..SpsSpec::default()
        })
        .unwrap();
        assert_eq!(s.bit_depth_luma() as u64, v + 8);
        assert_eq!(s.bit_depth_chroma() as u64, 16 - v);
    }
}

#[test]
fn bit_depth_out_of_range_is_rejected() {
    for v in [9u64, 248, 256, u32::MAX as u64 - 1] {
        let r = sps(&SpsSpec {
            bit_depth_luma_minus8: v,
            ..SpsSpec::default()
        });
        assert!(rejects_field(&r, "bit_depth_luma_minus8", v), "luma {v}");
        let r = sps(&SpsSpec {
            bit_depth_chroma_minus8: v,
            ..SpsSpec::default()
        });
        assert!(
            rejects_field(&r, "bit_depth_chroma_minus8", v),
            "chroma {v}"
        );
    }
}

// ---------------------------------------------------------------------------
// test_data regression
// ---------------------------------------------------------------------------

#[test]
fn test_data_clips_still_parse() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    for name in ["hevc_test.hevc", "sample_hevc.265"] {
        let data = std::fs::read(root.join(name)).unwrap();
        let s = parse_hevc(&data).unwrap();
        assert!(!s.sps_map.is_empty(), "{name}: no SPS");
        assert!(!s.slices.is_empty(), "{name}: no slices");
        for sps in s.sps_map.values() {
            assert!(sps.log2_max_pic_order_cnt_lsb_minus4 <= 12);
            assert!((16..=64).contains(&sps.ctb_size()));
        }
        assert!(!bitvue_hevc::extract_annex_b_frames(&data)
            .unwrap()
            .is_empty());
    }
}

// ---------------------------------------------------------------------------
// Property tests
// ---------------------------------------------------------------------------

/// Model of the spec constraints checked by parse_sps.
fn model_valid(s: &SpsSpec) -> bool {
    let min_cb = s.min_cb_minus3 + 3;
    let ctb = min_cb + s.diff_max_min_cb;
    let min_tb = s.min_tb_minus2 + 2;
    let max_tb = min_tb + s.diff_max_min_tb;
    s.bit_depth_luma_minus8 <= 8
        && s.bit_depth_chroma_minus8 <= 8
        && s.log2_max_poc_lsb_minus4 <= 12
        && (4..=6).contains(&ctb)
        && min_tb < min_cb
        && max_tb <= ctb.min(5)
}

fn small_or_huge() -> impl Strategy<Value = u64> {
    prop_oneof![4 => 0u64..16, 1 => 0u64..(u32::MAX as u64 - 1)]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Arbitrary bytes never panic, and any SPS accepted is within every checked range.
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..64)) {
        if let Ok(s) = parse_sps(&data) {
            prop_assert!(s.log2_max_pic_order_cnt_lsb_minus4 <= 12);
            prop_assert!((16..=64).contains(&s.ctb_size()));
            prop_assert!(s.bit_depth_luma() <= 16 && s.bit_depth_chroma() <= 16);
            let _ = s.max_poc_lsb();
            let _ = s.min_cb_size();
        }
        let _ = parse_hevc(&data);
    }

    /// Parser verdict matches the spec model; accepted values round-trip.
    #[test]
    fn parser_matches_model(
        bl in small_or_huge(), bc in small_or_huge(), poc in small_or_huge(),
        min_cb in small_or_huge(), diff_cb in small_or_huge(),
        min_tb in small_or_huge(), diff_tb in small_or_huge(),
        lt in proptest::option::of(0u64..3),
    ) {
        let spec = SpsSpec {
            bit_depth_luma_minus8: bl,
            bit_depth_chroma_minus8: bc,
            log2_max_poc_lsb_minus4: poc,
            min_cb_minus3: min_cb,
            diff_max_min_cb: diff_cb,
            min_tb_minus2: min_tb,
            diff_max_min_tb: diff_tb,
            long_term: lt,
        };
        let r = sps(&spec);
        prop_assert_eq!(r.is_ok(), model_valid(&spec), "{:?}", r.as_ref().err());
        match r {
            Ok(s) => {
                prop_assert_eq!(s.bit_depth_luma_minus8 as u64, bl);
                prop_assert_eq!(s.bit_depth_chroma_minus8 as u64, bc);
                prop_assert_eq!(s.log2_max_pic_order_cnt_lsb_minus4 as u64, poc);
                prop_assert_eq!(s.log2_min_luma_coding_block_size_minus3 as u64, min_cb);
                prop_assert_eq!(s.log2_diff_max_min_luma_coding_block_size as u64, diff_cb);
                prop_assert_eq!(s.log2_min_luma_transform_block_size_minus2 as u64, min_tb);
                prop_assert_eq!(s.log2_diff_max_min_luma_transform_block_size as u64, diff_tb);
                prop_assert_eq!(s.num_long_term_ref_pics_sps as u64, lt.unwrap_or(0));
            }
            Err(e) => prop_assert!(matches!(e, HevcError::InvalidData(_)), "{e}"),
        }
    }

    /// Any in-range POC LSB width reads and unwraps the slice POC without overflow.
    #[test]
    fn stream_poc_in_range(log2 in 0u64..=12, lsb in any::<u32>()) {
        let bits = (log2 + 4) as u32;
        let lsb = lsb as u64 & ((1u64 << bits) - 1);
        let spec = SpsSpec { log2_max_poc_lsb_minus4: log2, ..SpsSpec::default() };
        let s = parse_hevc(&stream(&spec, bits, lsb)).unwrap();
        prop_assert_eq!(s.slices.len(), 1);
        let max = 1i64 << bits;
        let expected = if lsb as i64 > max / 2 { lsb as i64 - max } else { lsb as i64 };
        prop_assert_eq!(s.slices[0].poc as i64, expected);
    }
}

bitvue_test_alloc::install!();
