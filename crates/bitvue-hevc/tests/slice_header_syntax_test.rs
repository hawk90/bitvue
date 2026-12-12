//! Slice segment header syntax (H.265 7.3.6.1) against hand-built SPS / PPS / slice RBSPs.
//!
//! Every stream here is written bit by bit, so each test controls exactly which syntax element
//! reaches the parser and where the fields that follow it start.

// The RPS and Annex B builders are used by the tests added with #851 and #859.
#![allow(dead_code)]

use bitvue_hevc::slice::{parse_slice_header, SliceHeader};
use bitvue_hevc::{parse_pps, parse_sps, HevcError, NalUnitType, Pps, Sps};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Bit writer
// ---------------------------------------------------------------------------

#[derive(Default, Clone)]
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
        let k = if v > 0 { 2 * v - 1 } else { -2 * v };
        self.ue(k as u64)
    }

    /// rbsp_trailing_bits() + byte alignment.
    fn finish(&mut self) -> Vec<u8> {
        let mut bits = self.bits.clone();
        bits.push(true);
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        bits.chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
            .collect()
    }
}

/// Insert emulation prevention bytes and prepend a start code and the 2-byte NAL header.
fn annexb_nal(nal_type: u8, temporal_id: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, nal_type << 1, temporal_id + 1];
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
// SPS / PPS builders
// ---------------------------------------------------------------------------

/// One st_ref_pic_set() as written (7.3.7).
#[derive(Clone, Debug)]
enum RpsSyntax {
    /// (delta_poc_s0_minus1, used_by_curr_pic_s0_flag) and the same for s1.
    Explicit {
        s0: Vec<(u64, bool)>,
        s1: Vec<(u64, bool)>,
    },
    /// inter_ref_pic_set_prediction_flag = 1. `delta_idx_minus1` is only written in a slice
    /// header (stRpsIdx == num_short_term_ref_pic_sets). `flags`: (used_by_curr_pic_flag,
    /// use_delta_flag); use_delta_flag is only written when used_by_curr_pic_flag is 0.
    Inter {
        delta_idx_minus1: u64,
        negative: bool,
        abs_delta_rps_minus1: u64,
        flags: Vec<(bool, bool)>,
    },
}

fn write_st_rps(w: &mut BitWriter, idx: usize, num_sets: usize, rps: &RpsSyntax) {
    if idx != 0 {
        w.flag(matches!(rps, RpsSyntax::Inter { .. }));
    }
    match rps {
        RpsSyntax::Explicit { s0, s1 } => {
            w.ue(s0.len() as u64).ue(s1.len() as u64);
            for &(d, used) in s0.iter().chain(s1) {
                w.ue(d).flag(used);
            }
        }
        RpsSyntax::Inter {
            delta_idx_minus1,
            negative,
            abs_delta_rps_minus1,
            flags,
        } => {
            if idx == num_sets {
                w.ue(*delta_idx_minus1);
            }
            w.flag(*negative).ue(*abs_delta_rps_minus1);
            for &(used, use_delta) in flags {
                w.flag(used);
                if !used {
                    w.flag(use_delta);
                }
            }
        }
    }
}

#[derive(Clone)]
struct SpsCfg {
    width: u64,
    height: u64,
    /// CtbLog2SizeY (MinCbLog2SizeY is 3).
    log2_ctb: u64,
    log2_max_poc_lsb_minus4: u64,
    max_sub_layers_minus1: u64,
    max_dec_pic_buffering_minus1: u64,
    /// Some(bits): scaling_list_enabled_flag and sps_scaling_list_data_present_flag set, followed
    /// by these scaling_list_data() bits.
    scaling_list_data: Option<BitWriter>,
    sao: bool,
    st_rps: Vec<RpsSyntax>,
    /// Some(entries): long_term_ref_pics_present_flag with (lt_ref_pic_poc_lsb_sps,
    /// used_by_curr_pic_lt_sps_flag) entries.
    long_term: Option<Vec<(u64, bool)>>,
    temporal_mvp: bool,
}

impl Default for SpsCfg {
    /// 64x64 4:2:0 8-bit, CTB 64 (one CTB), MaxPicOrderCntLsb 256, no RPS, no tools.
    fn default() -> Self {
        Self {
            width: 64,
            height: 64,
            log2_ctb: 6,
            log2_max_poc_lsb_minus4: 4,
            max_sub_layers_minus1: 0,
            max_dec_pic_buffering_minus1: 4,
            scaling_list_data: None,
            sao: false,
            st_rps: Vec::new(),
            long_term: None,
            temporal_mvp: false,
        }
    }
}

fn sps_rbsp(s: &SpsCfg) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).u(3, s.max_sub_layers_minus1).flag(true);
    // profile_tier_level(1, max_sub_layers_minus1): Main, level 3.1
    w.u(2, 0)
        .flag(false)
        .u(5, 1)
        .u(32, 0x6000_0000)
        .u(4, 0b1001);
    w.u(44, 0).u(8, 93);
    for _ in 0..s.max_sub_layers_minus1 {
        w.flag(false).flag(false); // sub_layer_profile/level_present_flag
    }
    if s.max_sub_layers_minus1 > 0 {
        for _ in s.max_sub_layers_minus1..8 {
            w.u(2, 0);
        }
    }
    w.ue(0).ue(1); // sps id, 4:2:0
    w.ue(s.width).ue(s.height).flag(false);
    w.ue(0).ue(0); // bit depths
    w.ue(s.log2_max_poc_lsb_minus4);
    w.flag(false); // sps_sub_layer_ordering_info_present_flag: one entry
    w.ue(s.max_dec_pic_buffering_minus1).ue(0).ue(0);
    w.ue(0).ue(s.log2_ctb - 3); // MinCb 8
    w.ue(0).ue(3); // MinTb 4, MaxTb 32
    w.ue(0).ue(0); // max_transform_hierarchy_depth inter/intra
    match &s.scaling_list_data {
        Some(bits) => {
            w.flag(true).flag(true);
            w.bits.extend_from_slice(&bits.bits);
        }
        None => {
            w.flag(false);
        }
    }
    w.flag(false).flag(s.sao).flag(false); // amp, sao, pcm
    w.ue(s.st_rps.len() as u64);
    for (i, rps) in s.st_rps.iter().enumerate() {
        write_st_rps(&mut w, i, s.st_rps.len(), rps);
    }
    match &s.long_term {
        Some(entries) => {
            w.flag(true).ue(entries.len() as u64);
            for &(lsb, used) in entries {
                w.u(s.log2_max_poc_lsb_minus4 as u32 + 4, lsb).flag(used);
            }
        }
        None => {
            w.flag(false);
        }
    }
    w.flag(s.temporal_mvp).flag(false); // temporal mvp, strong intra smoothing
    w.flag(false); // vui
    w.flag(false); // sps_extension_present_flag
    w.finish()
}

#[derive(Clone, Default)]
struct PpsCfg {
    dependent_slices: bool,
    output_flag_present: bool,
    num_extra_slice_header_bits: u64,
    cabac_init_present: bool,
    num_ref_idx_l0_default_minus1: u64,
    num_ref_idx_l1_default_minus1: u64,
    slice_chroma_qp_offsets: bool,
    weighted_pred: bool,
    weighted_bipred: bool,
    entropy_sync: bool,
    loop_filter_across_slices: bool,
    deblocking_override_enabled: bool,
    scaling_list_data: Option<BitWriter>,
    lists_modification: bool,
    header_extension: bool,
    /// Some(chroma_qp_offset_list_len_minus1): pps_range_extension() with
    /// chroma_qp_offset_list_enabled_flag set.
    chroma_qp_offset_list: Option<u64>,
}

fn pps_rbsp(p: &PpsCfg) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0); // pps id, sps id
    w.flag(p.dependent_slices)
        .flag(p.output_flag_present)
        .u(3, p.num_extra_slice_header_bits);
    w.flag(false).flag(p.cabac_init_present); // sign data hiding, cabac init present
    w.ue(p.num_ref_idx_l0_default_minus1)
        .ue(p.num_ref_idx_l1_default_minus1);
    w.se(0); // init_qp_minus26
    w.flag(false).flag(false).flag(false); // constrained intra, transform skip, cu qp delta
    w.se(0).se(0); // cb/cr qp offset
    w.flag(p.slice_chroma_qp_offsets)
        .flag(p.weighted_pred)
        .flag(p.weighted_bipred);
    w.flag(false).flag(false).flag(p.entropy_sync); // transquant bypass, tiles, entropy sync
    w.flag(p.loop_filter_across_slices);
    w.flag(p.deblocking_override_enabled);
    if p.deblocking_override_enabled {
        w.flag(true).flag(false).se(0).se(0); // override enabled, not disabled, beta/tc 0
    }
    match &p.scaling_list_data {
        Some(bits) => {
            w.flag(true);
            w.bits.extend_from_slice(&bits.bits);
        }
        None => {
            w.flag(false);
        }
    }
    w.flag(p.lists_modification).ue(0).flag(p.header_extension);
    match p.chroma_qp_offset_list {
        Some(len_minus1) => {
            w.flag(true); // pps_extension_present_flag
            w.flag(true).flag(false).flag(false).flag(false).u(4, 0);
            // pps_range_extension(): transform skip is off, so no log2_max_transform_skip size
            w.flag(false).flag(true); // cross component prediction, chroma qp offset list
            w.ue(0).ue(len_minus1);
            for _ in 0..=len_minus1 {
                w.se(1).se(-1);
            }
            w.ue(0).ue(0); // log2_sao_offset_scale luma/chroma
        }
        None => {
            w.flag(false);
        }
    }
    w.finish()
}

fn maps(s: &SpsCfg, p: &PpsCfg) -> (HashMap<u8, Sps>, HashMap<u8, Pps>) {
    let sps = parse_sps(&sps_rbsp(s)).expect("SPS");
    let pps = parse_pps(&pps_rbsp(p)).expect("PPS");
    (HashMap::from([(0, sps)]), HashMap::from([(0, pps)]))
}

fn header(
    s: &SpsCfg,
    p: &PpsCfg,
    nal_type: NalUnitType,
    w: &mut BitWriter,
) -> Result<SliceHeader, HevcError> {
    let (sps, pps) = maps(s, p);
    parse_slice_header(&w.finish(), &sps, &pps, nal_type)
}

// ---------------------------------------------------------------------------
// offset_len_minus1 (#852): ue(v) in 0..=31 (7.4.7.1)
// ---------------------------------------------------------------------------

/// IDR I slice with one entry point: `offset_len_minus1` and an entry point offset of
/// `offset_len_minus1 + 1` bits (capped at 64 for the writer).
fn entry_point_slice(offset_len_minus1: u64) -> BitWriter {
    let mut w = BitWriter::default();
    w.flag(true).flag(false).ue(0); // first slice, no_output_of_prior_pics, pps id
    w.ue(2); // slice_type I
    w.se(0); // slice_qp_delta
    w.ue(1).ue(offset_len_minus1); // num_entry_point_offsets, offset_len_minus1
    let bits = (offset_len_minus1 + 1).min(64) as u32;
    w.u(bits, (1u64 << (bits - 1)) | 1);
    w
}

fn wpp() -> PpsCfg {
    PpsCfg {
        entropy_sync: true,
        ..PpsCfg::default()
    }
}

#[test]
fn offset_len_accepts_1_to_32_bits() {
    for len_minus1 in [0u64, 1, 15, 30, 31] {
        let h = header(
            &SpsCfg::default(),
            &wpp(),
            NalUnitType::IdrNLp,
            &mut entry_point_slice(len_minus1),
        )
        .unwrap_or_else(|e| panic!("offset_len_minus1 {len_minus1}: {e}"));
        let bits = len_minus1 + 1;
        let want = ((1u64 << (bits - 1)) | 1) as u32;
        assert_eq!(h.entry_point_offset_minus1, vec![want], "{len_minus1}");
    }
}

/// 32 is the first value past the spec; 255 was cut to 0 by `as u8` and then read 0 bits; 256
/// to 1; u32::MAX - 1 overflowed `+ 1` in u32.
#[test]
fn offset_len_above_31_is_rejected() {
    for len_minus1 in [32u64, 63, 255, 256, 287, u32::MAX as u64 - 1] {
        let r = header(
            &SpsCfg::default(),
            &wpp(),
            NalUnitType::IdrNLp,
            &mut entry_point_slice(len_minus1),
        );
        match r {
            Err(HevcError::InvalidData(msg)) => {
                assert!(msg.contains("offset_len_minus1"), "{len_minus1}: {msg}");
                assert!(msg.contains(&len_minus1.to_string()), "{len_minus1}: {msg}");
            }
            other => panic!(
                "offset_len_minus1 {len_minus1}: {:?}",
                other.map(|h| h.entry_point_offset_minus1)
            ),
        }
    }
}

bitvue_test_alloc::install!();
