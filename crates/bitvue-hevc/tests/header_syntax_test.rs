//! SPS, PPS and slice segment header syntax (H.265 7.3.2.2, 7.3.2.3, 7.3.4, 7.3.6.1, 7.3.7)
//! against hand-built RBSPs.
//!
//! Every stream here is written bit by bit, so each test controls exactly which syntax element
//! reaches the parser and where the fields that follow it start.

use bitvue_hevc::slice::{parse_slice_header, SliceHeader};
use bitvue_hevc::{
    parse_hevc, parse_pps, parse_sps, HevcError, NalUnitType, Pps, ShortTermRefPicSet, SliceType,
    Sps,
};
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
    w.ue(0).ue(s.log2_ctb.min(5) - 2); // MinTb 4, MaxTb Min(CTB, 32)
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

// ---------------------------------------------------------------------------
// st_ref_pic_set() in the SPS (#851): 7.3.7, derivation 7-61 / 7-62
// ---------------------------------------------------------------------------

fn explicit(s0: &[(u64, bool)], s1: &[(u64, bool)]) -> RpsSyntax {
    RpsSyntax::Explicit {
        s0: s0.to_vec(),
        s1: s1.to_vec(),
    }
}

fn set(s0: &[(i32, bool)], s1: &[(i32, bool)], predicted: bool) -> ShortTermRefPicSet {
    ShortTermRefPicSet {
        inter_ref_pic_set_prediction_flag: predicted,
        delta_poc_s0: s0.iter().map(|e| e.0).collect(),
        used_by_curr_pic_s0: s0.iter().map(|e| e.1).collect(),
        delta_poc_s1: s1.iter().map(|e| e.0).collect(),
        used_by_curr_pic_s1: s1.iter().map(|e| e.1).collect(),
    }
}

fn rejects(r: Result<impl std::fmt::Debug, HevcError>, field: &str, value: &str) {
    match r {
        Err(HevcError::InvalidData(msg)) => {
            assert!(
                msg.contains(field) && msg.contains(value),
                "{field} {value}: {msg}"
            )
        }
        other => panic!("{field} {value}: {other:?}"),
    }
}

/// Set 0: S0 {-1, -3 (not used)}, S1 {+2}.
/// Set 1 from set 0, deltaRps -1: the reference picture itself becomes S0 -1 (the `deltaRps < 0`
/// branch), -1 -> -2, -3 -> -4 kept unused (used_by_curr_pic_flag 0, use_delta_flag 1), +2 -> +1.
/// Set 2 from set 1, deltaRps +2: -1 -> +1 dropped (use_delta_flag 0), -2 -> 0 (in neither list),
/// -4 -> -2, +1 -> +3 unused, the reference itself -> +2.
/// Set 3 from set 2, deltaRps -2: +2 -> 0 (in neither list), +3 -> +1 unused, -2 -> -4, the
/// reference itself -> -2.
/// Set 4 from set 3, deltaRps +5: -4 -> +1 and -2 -> +3 (S0 read backwards into S1), +1 -> +6 and
/// the reference itself (+5) dropped.
#[test]
fn sps_inter_rps_prediction_follows_7_61_and_7_62() {
    let cfg = SpsCfg {
        st_rps: vec![
            explicit(&[(0, true), (1, false)], &[(1, true)]),
            RpsSyntax::Inter {
                delta_idx_minus1: 0,
                negative: true,
                abs_delta_rps_minus1: 0,
                flags: vec![(true, true), (false, true), (true, true), (true, true)],
            },
            RpsSyntax::Inter {
                delta_idx_minus1: 0,
                negative: false,
                abs_delta_rps_minus1: 1,
                flags: vec![
                    (false, false),
                    (true, true),
                    (true, true),
                    (false, true),
                    (true, true),
                ],
            },
            RpsSyntax::Inter {
                delta_idx_minus1: 0,
                negative: true,
                abs_delta_rps_minus1: 1,
                flags: vec![(true, true), (true, true), (false, true), (true, true)],
            },
            RpsSyntax::Inter {
                delta_idx_minus1: 0,
                negative: false,
                abs_delta_rps_minus1: 4,
                flags: vec![(true, true), (true, true), (false, false), (false, false)],
            },
        ],
        long_term: Some(vec![(5, true), (9, false)]),
        temporal_mvp: true,
        ..SpsCfg::default()
    };
    let sps = parse_sps(&sps_rbsp(&cfg)).unwrap();
    assert_eq!(sps.num_short_term_ref_pic_sets, 5);
    assert_eq!(
        sps.st_ref_pic_sets,
        [
            set(&[(-1, true), (-3, false)], &[(2, true)], false),
            set(&[(-1, true), (-2, true), (-4, false)], &[(1, true)], true),
            set(&[(-2, true)], &[(2, true), (3, false)], true),
            set(&[(-2, true), (-4, true)], &[(1, false)], true),
            set(&[], &[(1, true), (3, true)], true),
        ]
    );
    assert_eq!(sps.st_ref_pic_sets[1].num_used_by_curr(), 3);
    assert_eq!(sps.st_ref_pic_sets[2].num_delta_pocs(), 3);
    // The fields after the sets are read where they are.
    assert_eq!(sps.lt_ref_pic_poc_lsb_sps, [5, 9]);
    assert_eq!(sps.used_by_curr_pic_lt_sps_flag, [true, false]);
    assert!(sps.sps_temporal_mvp_enabled_flag);
    assert!(!sps.vui_parameters_present_flag);
}

#[test]
fn sps_rps_size_is_bounded_by_max_dec_pic_buffering() {
    let with = |dpb: u64, rps: RpsSyntax| SpsCfg {
        max_dec_pic_buffering_minus1: dpb,
        st_rps: vec![rps],
        ..SpsCfg::default()
    };
    let four = [(0, true); 4];
    // num_negative_pics 0..=dpb, num_positive_pics 0..=dpb - num_negative_pics
    let sps = parse_sps(&sps_rbsp(&with(4, explicit(&four, &[])))).unwrap();
    assert_eq!(sps.st_ref_pic_sets[0].delta_poc_s0, [-1, -2, -3, -4]);
    let sps = parse_sps(&sps_rbsp(&with(4, explicit(&[(0, true)], &[(0, true); 3])))).unwrap();
    assert_eq!(sps.st_ref_pic_sets[0].delta_poc_s1, [1, 2, 3]);
    rejects(
        parse_sps(&sps_rbsp(&with(3, explicit(&four, &[])))),
        "num_negative_pics",
        "4",
    );
    rejects(
        parse_sps(&sps_rbsp(&with(4, explicit(&four, &[(0, true)])))),
        "num_positive_pics",
        "1",
    );
    // A predicted set that grows past the bound: deltaRps -1 on S0 {-1, -2, -3, -4} gives
    // -2..-5 plus the reference picture itself as -1, five pictures.
    let grow = SpsCfg {
        max_dec_pic_buffering_minus1: 4,
        st_rps: vec![
            explicit(&four, &[]),
            RpsSyntax::Inter {
                delta_idx_minus1: 0,
                negative: true,
                abs_delta_rps_minus1: 0,
                flags: vec![(true, true); 5],
            },
        ],
        ..SpsCfg::default()
    };
    rejects(parse_sps(&sps_rbsp(&grow)), "predicted RPS", "5");
}

#[test]
fn sps_rps_ranges_are_checked() {
    let one = |d: u64| SpsCfg {
        st_rps: vec![explicit(&[(d, true)], &[])],
        ..SpsCfg::default()
    };
    assert_eq!(
        parse_sps(&sps_rbsp(&one(32767))).unwrap().st_ref_pic_sets[0].delta_poc_s0,
        [-32768]
    );
    rejects(
        parse_sps(&sps_rbsp(&one(32768))),
        "delta_poc_s0_minus1",
        "32768",
    );
    let pos = SpsCfg {
        st_rps: vec![explicit(&[], &[(40000, true)])],
        ..SpsCfg::default()
    };
    rejects(parse_sps(&sps_rbsp(&pos)), "delta_poc_s1_minus1", "40000");
    let abs = SpsCfg {
        st_rps: vec![
            explicit(&[(0, true)], &[]),
            RpsSyntax::Inter {
                delta_idx_minus1: 0,
                negative: false,
                abs_delta_rps_minus1: 32768,
                flags: vec![(true, true); 2],
            },
        ],
        ..SpsCfg::default()
    };
    rejects(parse_sps(&sps_rbsp(&abs)), "abs_delta_rps_minus1", "32768");

    // num_short_term_ref_pic_sets 0..=64
    let sets = |n: usize| SpsCfg {
        st_rps: vec![explicit(&[], &[]); n],
        ..SpsCfg::default()
    };
    assert_eq!(
        parse_sps(&sps_rbsp(&sets(64)))
            .unwrap()
            .st_ref_pic_sets
            .len(),
        64
    );
    rejects(
        parse_sps(&sps_rbsp(&sets(65))),
        "num_short_term_ref_pic_sets",
        "65",
    );
    // num_long_term_ref_pics_sps 0..=32
    let lt = |n: usize| SpsCfg {
        long_term: Some(vec![(1, true); n]),
        ..SpsCfg::default()
    };
    assert_eq!(
        parse_sps(&sps_rbsp(&lt(32)))
            .unwrap()
            .num_long_term_ref_pics_sps,
        32
    );
    rejects(
        parse_sps(&sps_rbsp(&lt(33))),
        "num_long_term_ref_pics_sps",
        "33",
    );
    // sps_max_dec_pic_buffering_minus1 0..=15
    let dpb = |n: u64| SpsCfg {
        max_dec_pic_buffering_minus1: n,
        ..SpsCfg::default()
    };
    assert!(parse_sps(&sps_rbsp(&dpb(15))).is_ok());
    rejects(
        parse_sps(&sps_rbsp(&dpb(16))),
        "sps_max_dec_pic_buffering_minus1",
        "16",
    );
}

// ---------------------------------------------------------------------------
// scaling_list_data() in the SPS and PPS (#851): 7.3.4
// ---------------------------------------------------------------------------

/// One scaling list as written.
#[derive(Clone)]
enum ListSyntax {
    /// scaling_list_pred_mode_flag 0 with this scaling_list_pred_matrix_id_delta.
    Pred(u64),
    /// scaling_list_pred_mode_flag 1: scaling_list_dc_coef_minus8 (sizeId > 1) and every
    /// scaling_list_delta_coef.
    Coded(i64, Vec<i64>),
}

/// scaling_list_data() with `f(sizeId, matrixId)` for each list.
fn scaling_bits(f: impl Fn(usize, usize) -> ListSyntax) -> BitWriter {
    let mut w = BitWriter::default();
    for size_id in 0..4 {
        let step = if size_id == 3 { 3 } else { 1 };
        for matrix_id in (0..6).step_by(step) {
            match f(size_id, matrix_id) {
                ListSyntax::Pred(delta) => {
                    w.flag(false).ue(delta);
                }
                ListSyntax::Coded(dc, deltas) => {
                    w.flag(true);
                    if size_id > 1 {
                        w.se(dc);
                    }
                    for d in deltas {
                        w.se(d);
                    }
                }
            }
        }
    }
    w
}

/// Every list coded: DC 8 + 2 * matrixId, first delta 1 + matrixId, then deltas of 1 (nextCoef
/// starts at 8 for sizeId 0 and 1, at the DC value for 2 and 3).
fn coded_lists(size_id: usize, matrix_id: usize) -> ListSyntax {
    let n = if size_id == 0 { 16 } else { 64 };
    let mut deltas = vec![1; n];
    deltas[0] = 1 + matrix_id as i64; // first coefficient 9 + matrixId
    ListSyntax::Coded(2 * matrix_id as i64, deltas)
}

#[test]
fn sps_scaling_list_is_read_and_the_fields_after_it_line_up() {
    let cfg = SpsCfg {
        scaling_list_data: Some(scaling_bits(coded_lists)),
        sao: true,
        st_rps: vec![explicit(&[(0, true)], &[])],
        temporal_mvp: true,
        ..SpsCfg::default()
    };
    let sps = parse_sps(&sps_rbsp(&cfg)).unwrap();
    let data = sps.scaling_list_data.as_ref().unwrap();
    assert_eq!(data.lists[0][5][..3], [14, 15, 16]);
    assert_eq!(data.lists[2][1].len(), 64);
    // sizeId > 1 starts nextCoef at the DC value (8 + 2 * 1), not at 8
    assert_eq!(data.lists[2][1][0], 10 + 2);
    assert_eq!(data.lists[2][1][63], 10 + 2 + 63);
    assert_eq!(data.dc[1], [8, 16, 16, 14, 16, 16]);
    assert!(sps.sample_adaptive_offset_enabled_flag);
    assert_eq!(sps.st_ref_pic_sets[0].delta_poc_s0, [-1]);
    assert!(sps.sps_temporal_mvp_enabled_flag);
}

/// scaling_list_pred_matrix_id_delta 0 is the default list (Tables 7-5, 7-6), anything else a copy
/// of refMatrixId = matrixId - delta * (sizeId == 3 ? 3 : 1), DC included (7.4.5).
#[test]
fn predicted_scaling_lists_copy_the_reference_or_the_default() {
    let f = |size_id: usize, matrix_id: usize| match (size_id, matrix_id) {
        (1, 2) | (3, 3) => ListSyntax::Pred(1),
        (2, 5) => ListSyntax::Pred(5),
        (1, 4) | (2, 0) | (2, 2) | (2, 3) => ListSyntax::Pred(0),
        _ => coded_lists(size_id, matrix_id),
    };
    let sps = parse_sps(&sps_rbsp(&SpsCfg {
        scaling_list_data: Some(scaling_bits(f)),
        ..SpsCfg::default()
    }))
    .unwrap();
    let data = sps.scaling_list_data.unwrap();
    assert_eq!(data.lists[1][2], data.lists[1][1]);
    assert_eq!(data.lists[3][3], data.lists[3][0]);
    assert_eq!(data.dc[1][3], data.dc[1][0]);
    assert_eq!(data.lists[2][5], data.lists[2][0]);
    assert_eq!(data.dc[0][5], 16); // copied from the default [2][0]
                                   // Table 7-6, i = 0, 10, 63: intra 16 16 115, inter 16 17 91
    let intra = &data.lists[2][0];
    let inter = &data.lists[1][4];
    assert_eq!((intra[0], intra[10], intra[63]), (16, 17, 115));
    assert_eq!((inter[0], inter[10], inter[63]), (16, 17, 91));
    // matrixId 0..=2 are intra, 3..=5 inter
    assert_eq!(&data.lists[2][2], intra);
    assert_eq!(&data.lists[2][3], inter);
}

#[test]
fn scaling_list_ranges_are_checked() {
    let sps_with = |f: &dyn Fn(usize, usize) -> ListSyntax| {
        parse_sps(&sps_rbsp(&SpsCfg {
            scaling_list_data: Some(scaling_bits(f)),
            ..SpsCfg::default()
        }))
    };
    // pred_matrix_id_delta: 0..=matrixId, 0..=matrixId / 3 for sizeId 3
    rejects(
        sps_with(&|s, m| {
            if (s, m) == (0, 1) {
                ListSyntax::Pred(2)
            } else {
                ListSyntax::Pred(0)
            }
        }),
        "scaling_list_pred_matrix_id_delta[0][1]",
        "2",
    );
    rejects(
        sps_with(&|s, m| {
            if (s, m) == (3, 3) {
                ListSyntax::Pred(2)
            } else {
                ListSyntax::Pred(0)
            }
        }),
        "scaling_list_pred_matrix_id_delta[3][3]",
        "2",
    );
    // scaling_list_dc_coef_minus8: -7..=247
    let dc = |v: i64| {
        move |s: usize, m: usize| {
            if (s, m) == (2, 0) {
                ListSyntax::Coded(v, vec![0; 64])
            } else {
                ListSyntax::Pred(0)
            }
        }
    };
    assert_eq!(
        sps_with(&dc(-7)).unwrap().scaling_list_data.unwrap().dc[0][0],
        1
    );
    assert_eq!(
        sps_with(&dc(247)).unwrap().scaling_list_data.unwrap().dc[0][0],
        255
    );
    rejects(sps_with(&dc(-8)), "scaling_list_dc_coef_minus8", "-8");
    rejects(sps_with(&dc(248)), "scaling_list_dc_coef_minus8", "248");
    // scaling_list_delta_coef: -128..=127, and no coefficient may become 0
    let delta = |v: i64| {
        move |s: usize, _: usize| {
            if s == 0 {
                let mut d = vec![0; 16];
                d[0] = v;
                ListSyntax::Coded(0, d)
            } else {
                ListSyntax::Pred(0)
            }
        }
    };
    assert_eq!(
        sps_with(&delta(-128))
            .unwrap()
            .scaling_list_data
            .unwrap()
            .lists[0][0][0],
        136
    );
    assert_eq!(
        sps_with(&delta(127))
            .unwrap()
            .scaling_list_data
            .unwrap()
            .lists[0][0][0],
        135
    );
    rejects(sps_with(&delta(128)), "scaling_list_delta_coef", "128");
    rejects(sps_with(&delta(-129)), "scaling_list_delta_coef", "-129");
    rejects(sps_with(&delta(-8)), "coefficient 0", "");
}

/// pps_scaling_list_data_present_flag: the lists and the fields after them.
#[test]
fn pps_scaling_list_is_read_and_the_fields_after_it_line_up() {
    let cfg = PpsCfg {
        scaling_list_data: Some(scaling_bits(coded_lists)),
        lists_modification: true,
        header_extension: true,
        ..PpsCfg::default()
    };
    let pps = parse_pps(&pps_rbsp(&cfg)).unwrap();
    assert!(pps.pps_scaling_list_data_present_flag);
    assert_eq!(pps.scaling_list_data.unwrap().lists[3][3][0], 14 + 4);
    assert!(pps.lists_modification_present_flag);
    assert_eq!(pps.log2_parallel_merge_level_minus2, 0);
    assert!(pps.slice_segment_header_extension_present_flag);
}

// ---------------------------------------------------------------------------
// Slice segments after the first one of a picture (#859): 7.3.6.1
// ---------------------------------------------------------------------------

/// A slice segment of an IDR picture with `first_slice_segment_in_pic_flag` 0:
/// [dependent_slice_segment_flag], slice_segment_address in `address_bits`, and for an
/// independent segment slice_type I and slice_qp_delta.
fn later_idr_segment(
    dependent: Option<bool>,
    address_bits: u32,
    address: u64,
    qp_delta: i64,
) -> BitWriter {
    let mut w = BitWriter::default();
    w.flag(false).flag(false).ue(0); // not first, no_output_of_prior_pics, pps id
    if let Some(d) = dependent {
        w.flag(d);
    }
    w.u(address_bits, address);
    if dependent != Some(true) {
        w.ue(2).se(qp_delta);
    }
    w
}

/// slice_segment_address is u(v) with Ceil(Log2(PicSizeInCtbsY)) bits: 0 bits for one CTB, and
/// 1, 2, 3 bits for 2, 4, 6 CTBs (a power of two needs one bit less than its bit length).
#[test]
fn slice_segment_address_uses_ceil_log2_of_the_picture_size_in_ctbs() {
    // (width, height, CtbLog2SizeY, PicSizeInCtbsY, bits)
    for (width, height, log2_ctb, ctbs, bits) in [
        (64, 64, 6, 1u64, 0u32),
        (128, 64, 6, 2, 1),
        (64, 64, 5, 4, 2),
        (96, 64, 5, 6, 3),
        (1920, 1080, 6, 510, 9),
        (1920, 1088, 4, 8160, 13),
    ] {
        let sps = SpsCfg {
            width,
            height,
            log2_ctb,
            ..SpsCfg::default()
        };
        let address = ctbs - 1;
        let h = header(
            &sps,
            &PpsCfg::default(),
            NalUnitType::IdrNLp,
            &mut later_idr_segment(None, bits, address, 5),
        )
        .unwrap_or_else(|e| panic!("{width}x{height}: {e}"));
        assert_eq!(h.slice_segment_address as u64, address, "{width}x{height}");
        assert_eq!(h.slice_type, SliceType::I, "{width}x{height}");
        assert_eq!(h.slice_qp_delta, 5, "{width}x{height}");
    }
}

/// slice_segment_address: 0..PicSizeInCtbsY - 1 (7.4.7.1).
#[test]
fn slice_segment_address_past_the_picture_is_rejected() {
    let sps = SpsCfg {
        width: 96,
        log2_ctb: 5,
        ..SpsCfg::default()
    };
    for address in [6, 7] {
        let r = header(
            &sps,
            &PpsCfg::default(),
            NalUnitType::IdrNLp,
            &mut later_idr_segment(None, 3, address, 0),
        );
        rejects(r, "slice_segment_address", &address.to_string());
    }
}

/// One IDR picture of 4 CTBs in four slice segments: independent (first, qp +3), dependent at 1,
/// independent at 2 (qp -2), dependent at 3. A dependent segment takes the slice header fields
/// of the independent segment before it (7.4.7.1).
fn dependent_segments_stream() -> Vec<u8> {
    let sps = SpsCfg {
        log2_ctb: 5,
        ..SpsCfg::default()
    };
    let pps = PpsCfg {
        dependent_slices: true,
        ..PpsCfg::default()
    };
    let mut first = BitWriter::default();
    first.flag(true).flag(false).ue(0).ue(2).se(3);
    let mut out = annexb_nal(33, 0, &sps_rbsp(&sps));
    out.extend(annexb_nal(34, 0, &pps_rbsp(&pps)));
    out.extend(annexb_nal(20, 0, &first.finish()));
    for (dependent, address, qp) in [(true, 1, 0), (false, 2, -2), (true, 3, 0)] {
        let rbsp = later_idr_segment(Some(dependent), 2, address, qp).finish();
        out.extend(annexb_nal(20, 0, &rbsp));
    }
    out
}

#[test]
fn dependent_slice_segments_inherit_the_preceding_independent_header() {
    let s = parse_hevc(&dependent_segments_stream()).unwrap();
    let got: Vec<_> = s
        .slices
        .iter()
        .map(|p| {
            let h = &p.header;
            (
                h.first_slice_segment_in_pic_flag,
                h.dependent_slice_segment_flag,
                h.slice_segment_address,
                h.slice_type,
                h.slice_qp_delta,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (true, false, 0, SliceType::I, 3),
            (false, true, 1, SliceType::I, 3),
            (false, false, 2, SliceType::I, -2),
            (false, true, 3, SliceType::I, -2),
        ]
    );
    assert_eq!(s.frame_count(), 1);
}

/// Without the independent segment it belongs to, a dependent segment has no slice header
/// fields to take: an error, not a header full of defaults.
#[test]
fn a_dependent_segment_without_its_independent_one_is_an_error() {
    let sps = SpsCfg {
        log2_ctb: 5,
        ..SpsCfg::default()
    };
    let pps = PpsCfg {
        dependent_slices: true,
        ..PpsCfg::default()
    };
    let r = header(
        &sps,
        &pps,
        NalUnitType::IdrNLp,
        &mut later_idr_segment(Some(true), 2, 1, 0),
    );
    rejects(r, "dependent slice segment", "");
    // In a stream: the independent segment is lost (its PPS id names no PPS), so the dependent
    // segments after it are dropped instead of taking the previous picture's header.
    let mut data = dependent_segments_stream();
    let second_independent = data
        .windows(6)
        .enumerate()
        .filter(|(_, w)| w[..4] == [0, 0, 0, 1] && w[4] == 20 << 1)
        .map(|(i, _)| i)
        .nth(2)
        .unwrap();
    // pps id ue(0) '1' -> ue(1) '010': overwrite the first payload byte's top bits so the
    // segment names PPS 1 (not present).
    let byte = &mut data[second_independent + 6];
    *byte = (*byte & 0b1100_0000) | 0b0001_0000 | (*byte & 0b0000_1111);
    let s = parse_hevc(&data).unwrap();
    let addresses: Vec<_> = s
        .slices
        .iter()
        .map(|p| p.header.slice_segment_address)
        .collect();
    assert_eq!(addresses, [0, 1]);
}

bitvue_test_alloc::install!();
