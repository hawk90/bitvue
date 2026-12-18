//! SPS, PPS and slice segment header syntax (H.265 7.3.2.2, 7.3.2.3, 7.3.4, 7.3.6.1, 7.3.7)
//! against hand-built RBSPs.
//!
//! Every stream here is written bit by bit, so each test controls exactly which syntax element
//! reaches the parser and where the fields that follow it start.

use bitvue_hevc::slice::{parse_slice_header, SliceHeader};
use bitvue_hevc::{
    extract_annex_b_frames, parse_hevc, parse_pps, parse_sps, HevcError, NalUnitType, Pps,
    ShortTermRefPicSet, SliceType, Sps,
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
    chroma_format_idc: u64,
    separate_colour_plane: bool,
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
            chroma_format_idc: 1,
            separate_colour_plane: false,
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
    w.ue(0).ue(s.chroma_format_idc); // sps id
    if s.chroma_format_idc == 3 {
        w.flag(s.separate_colour_plane);
    }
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
    /// Some((num_tile_columns_minus1, num_tile_rows_minus1)): uniformly spaced tiles.
    tiles: Option<(u64, u64)>,
    /// pps_deblocking_filter_disabled_flag (deblocking_filter_control_present_flag set).
    deblocking_disabled: bool,
    /// pps_beta_offset_div2, pps_tc_offset_div2 (written when the filter is not disabled).
    deblocking_offsets: (i64, i64),
    /// transform_skip_enabled_flag; with `chroma_qp_offset_list` the range extension then has
    /// log2_max_transform_skip_block_size_minus2.
    transform_skip: bool,
    init_qp_minus26: i64,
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
    w.se(p.init_qp_minus26);
    // constrained intra, transform skip, cu qp delta
    w.flag(false).flag(p.transform_skip).flag(false);
    w.se(0).se(0); // cb/cr qp offset
    w.flag(p.slice_chroma_qp_offsets)
        .flag(p.weighted_pred)
        .flag(p.weighted_bipred);
    // transquant bypass, tiles, entropy sync
    w.flag(false).flag(p.tiles.is_some()).flag(p.entropy_sync);
    if let Some((columns_minus1, rows_minus1)) = p.tiles {
        // uniform_spacing_flag 1, loop_filter_across_tiles_enabled_flag 0
        w.ue(columns_minus1).ue(rows_minus1).flag(true).flag(false);
    }
    w.flag(p.loop_filter_across_slices);
    w.flag(p.deblocking_override_enabled || p.deblocking_disabled);
    if p.deblocking_override_enabled || p.deblocking_disabled {
        w.flag(p.deblocking_override_enabled)
            .flag(p.deblocking_disabled);
        if !p.deblocking_disabled {
            w.se(p.deblocking_offsets.0).se(p.deblocking_offsets.1);
        }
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
            // pps_range_extension(): log2_max_transform_skip_block_size_minus2 with transform skip
            if p.transform_skip {
                w.ue(1);
            }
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
        prediction: None,
    }
}

/// The derived set without the prediction syntax it was coded with, for comparison with `set`.
fn derived(s: &ShortTermRefPicSet) -> ShortTermRefPicSet {
    ShortTermRefPicSet {
        prediction: None,
        ..s.clone()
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
        sps.st_ref_pic_sets.iter().map(derived).collect::<Vec<_>>(),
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

// ---------------------------------------------------------------------------
// Slice header fields after slice_pic_order_cnt_lsb (#851): 7.3.6.1-7.3.6.3
// ---------------------------------------------------------------------------

/// TRAIL_R slice up to and including slice_pic_order_cnt_lsb (8 bits).
fn trail_slice(slice_type: u64, poc_lsb: u64) -> BitWriter {
    let mut w = BitWriter::default();
    w.flag(true).ue(0).ue(slice_type).u(8, poc_lsb);
    w
}

fn sps_sets(n: usize) -> SpsCfg {
    SpsCfg {
        st_rps: (0..n as u64).map(|d| explicit(&[(d, true)], &[])).collect(),
        ..SpsCfg::default()
    }
}

/// short_term_ref_pic_set_idx is u(v) with Ceil(Log2(num_short_term_ref_pic_sets)) bits: 1, 2,
/// 3 bits for 2, 4, 5 sets (4 used to take 3 bits).
#[test]
fn short_term_ref_pic_set_idx_uses_ceil_log2_of_the_set_count() {
    for (sets, bits) in [(2usize, 1u32), (4, 2), (5, 3), (64, 6)] {
        let idx = sets as u64 - 1;
        let mut w = trail_slice(2, 9);
        w.flag(true).u(bits, idx).se(-4);
        let h = header(
            &sps_sets(sets),
            &PpsCfg::default(),
            NalUnitType::TrailR,
            &mut w,
        )
        .unwrap_or_else(|e| panic!("{sets} sets: {e}"));
        assert_eq!(h.short_term_ref_pic_set_idx as u64, idx, "{sets} sets");
        assert_eq!(h.slice_qp_delta, -4, "{sets} sets");
        // the set picked from the SPS: S0 {-(idx + 1)}
        assert_eq!(h.num_pic_total_curr, 1, "{sets} sets");
        assert!(h.st_ref_pic_set.is_none());
    }
    // one set: no index is coded
    let mut w = trail_slice(2, 9);
    w.flag(true).se(3);
    let h = header(
        &sps_sets(1),
        &PpsCfg::default(),
        NalUnitType::TrailR,
        &mut w,
    )
    .unwrap();
    assert_eq!((h.short_term_ref_pic_set_idx, h.slice_qp_delta), (0, 3));
}

#[test]
fn short_term_ref_pic_set_idx_out_of_range_is_rejected() {
    let mut w = trail_slice(2, 9);
    w.flag(true).u(2, 3).se(0);
    rejects(
        header(
            &sps_sets(3),
            &PpsCfg::default(),
            NalUnitType::TrailR,
            &mut w,
        ),
        "short_term_ref_pic_set_idx",
        "3",
    );
    let mut w = trail_slice(2, 9);
    w.flag(true).se(0);
    rejects(
        header(
            &sps_sets(0),
            &PpsCfg::default(),
            NalUnitType::TrailR,
            &mut w,
        ),
        "short_term_ref_pic_set_sps_flag",
        "",
    );
}

/// The slice's own st_ref_pic_set(num_short_term_ref_pic_sets) may be predicted from any SPS set:
/// delta_idx_minus1 is coded here (7.3.7). With SPS sets S0 {-1} and S0 {-2}, delta_idx_minus1 1
/// picks set 0; deltaRps -1 gives S0 {-1, -2}.
#[test]
fn slice_rps_predicted_from_an_earlier_sps_set_reads_delta_idx() {
    let sps = SpsCfg {
        st_rps: vec![explicit(&[(0, true)], &[]), explicit(&[(1, true)], &[])],
        ..SpsCfg::default()
    };
    let mut w = trail_slice(2, 9);
    w.flag(false);
    write_st_rps(
        &mut w,
        2,
        2,
        &RpsSyntax::Inter {
            delta_idx_minus1: 1,
            negative: true,
            abs_delta_rps_minus1: 0,
            flags: vec![(true, true), (true, true)],
        },
    );
    w.se(7);
    let h = header(&sps, &PpsCfg::default(), NalUnitType::TrailR, &mut w).unwrap();
    assert_eq!(
        h.st_ref_pic_set.as_ref().map(derived),
        Some(set(&[(-1, true), (-2, true)], &[], true))
    );
    assert_eq!(h.num_pic_total_curr, 2);
    assert_eq!(h.slice_qp_delta, 7);

    // delta_idx_minus1 2 would point before set 0
    let mut w = trail_slice(2, 9);
    w.flag(false);
    write_st_rps(
        &mut w,
        2,
        2,
        &RpsSyntax::Inter {
            delta_idx_minus1: 2,
            negative: true,
            abs_delta_rps_minus1: 0,
            flags: vec![(true, true); 2],
        },
    );
    rejects(
        header(&sps, &PpsCfg::default(), NalUnitType::TrailR, &mut w),
        "delta_idx_minus1",
        "2",
    );
}

/// SPS long-term entries (lsb 4, 8, 12; used, unused, used): two taken by lt_idx_sps (2 bits for
/// 3 entries) and one coded, with delta_poc_msb_cycle_lt; then a list modification whose
/// list_entry width is Ceil(Log2(NumPicTotalCurr)) = Ceil(Log2(1 + 2)) = 2 bits.
fn long_term_sps() -> SpsCfg {
    SpsCfg {
        st_rps: vec![explicit(&[(0, true)], &[])],
        long_term: Some(vec![(4, true), (8, false), (12, true)]),
        max_dec_pic_buffering_minus1: 6,
        ..SpsCfg::default()
    }
}

fn long_term_slice(
    num_lt_sps: u64,
    lt_idx: &[u64],
    num_lt_pics: u64,
    entries: &[u64],
) -> BitWriter {
    let mut w = trail_slice(1, 30); // P
    w.flag(true); // short_term_ref_pic_set_sps_flag, one set: no index
    w.ue(num_lt_sps).ue(num_lt_pics);
    for &idx in lt_idx {
        w.u(2, idx).flag(false); // lt_idx_sps, delta_poc_msb_present_flag
    }
    for _ in 0..num_lt_pics {
        w.u(8, 20).flag(true).flag(true).ue(3); // poc_lsb_lt, used, msb present, cycle 3
    }
    w.flag(true).ue(entries.len() as u64 - 1); // num_ref_idx_active_override_flag, l0
    w.flag(true); // ref_pic_list_modification_flag_l0
    for &e in entries {
        w.u(2, e);
    }
    w.ue(1).se(-6); // five_minus_max_num_merge_cand, slice_qp_delta
    w
}

#[test]
fn long_term_pictures_and_list_modification_are_read_in_place() {
    let pps = PpsCfg {
        lists_modification: true,
        ..PpsCfg::default()
    };
    let mut w = long_term_slice(2, &[2, 1], 1, &[2, 0, 1]);
    let h = header(&long_term_sps(), &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert_eq!((h.num_long_term_sps, h.num_long_term_pics), (2, 1));
    assert_eq!(h.lt_idx_sps, [2, 1]);
    assert_eq!(h.poc_lsb_lt, [12, 8, 20]);
    assert_eq!(h.used_by_curr_pic_lt, [true, false, true]);
    assert_eq!(h.delta_poc_msb_present_flag, [false, false, true]);
    assert_eq!(h.delta_poc_msb_cycle_lt, [0, 0, 3]);
    // S0 {-1} used + lt 12 + lt 20
    assert_eq!(h.num_pic_total_curr, 3);
    let m = h.ref_pic_list_modification.as_ref().unwrap();
    assert!(m.ref_pic_list_modification_flag_l0);
    assert_eq!(m.list_entry_l0, [2, 0, 1]);
    assert_eq!(h.five_minus_max_num_merge_cand, 1);
    assert_eq!(h.slice_qp_delta, -6);
}

#[test]
fn long_term_and_list_entry_ranges_are_checked() {
    let pps = PpsCfg {
        lists_modification: true,
        ..PpsCfg::default()
    };
    let sps = long_term_sps();
    let parse = |w: &mut BitWriter| header(&sps, &pps, NalUnitType::TrailR, w);
    rejects(
        parse(&mut long_term_slice(4, &[0, 1, 2, 0], 0, &[0])),
        "num_long_term_sps",
        "4",
    );
    rejects(
        parse(&mut long_term_slice(1, &[3], 0, &[0])),
        "lt_idx_sps",
        "3",
    );
    // max_dec_pic_buffering_minus1 6 - one short-term picture - two from the SPS: at most 3
    assert!(parse(&mut long_term_slice(2, &[0, 2], 3, &[0])).is_ok());
    rejects(
        parse(&mut long_term_slice(2, &[0, 2], 4, &[0])),
        "num_long_term_pics",
        "4",
    );
    rejects(
        parse(&mut long_term_slice(2, &[2, 1], 1, &[3])),
        "list_entry",
        "3",
    );
}

/// B slice, weighted_bipred_flag: pred_weight_table() for 2 + 1 references with chroma, then the
/// collocated picture from list 1 (collocated_from_l0_flag 0, collocated_ref_idx < 1 + 0: not
/// coded), and the fields after it.
#[test]
fn pred_weight_table_and_collocated_fields_are_read_in_place() {
    let sps = SpsCfg {
        st_rps: vec![explicit(&[(0, true)], &[(0, true)])],
        temporal_mvp: true,
        sao: true,
        ..SpsCfg::default()
    };
    let pps = PpsCfg {
        weighted_bipred: true,
        cabac_init_present: true,
        slice_chroma_qp_offsets: true,
        deblocking_override_enabled: true,
        loop_filter_across_slices: true,
        chroma_qp_offset_list: Some(1),
        ..PpsCfg::default()
    };
    let mut w = trail_slice(0, 40); // B
    w.flag(true); // RPS from the SPS
    w.flag(true); // slice_temporal_mvp_enabled_flag
    w.flag(true).flag(false); // SAO luma, chroma
    w.flag(true).ue(1).ue(0); // override: l0 2 refs, l1 1 ref
    w.flag(false).flag(true); // mvd_l1_zero_flag, cabac_init_flag
    w.flag(false); // collocated_from_l0_flag: l1 has one ref, no collocated_ref_idx
                   // pred_weight_table: denom 6, chroma denom 6 - 2
    w.ue(6).se(-2);
    w.flag(true).flag(false); // luma_weight_l0_flag[0..2]
    w.flag(false).flag(true); // chroma_weight_l0_flag[0..2]
    w.se(5).se(-3); // [0] luma delta weight, offset
    w.se(-1).se(2).se(4).se(-5); // [1] chroma (weight, offset) x2
    w.flag(false).flag(true); // l1: luma flag, chroma flag
    w.se(0).se(0).se(1).se(1);
    w.ue(4); // five_minus_max_num_merge_cand
    w.se(2).se(-12).se(12); // slice_qp_delta, cb, cr
    w.flag(true); // cu_chroma_qp_offset_enabled_flag
    w.flag(true).flag(false).se(-6).se(6); // deblocking override, not disabled, beta, tc
    w.flag(true); // slice_loop_filter_across_slices_enabled_flag
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert!(h.slice_temporal_mvp_enabled_flag);
    assert!(h.slice_sao_luma_flag && !h.slice_sao_chroma_flag);
    assert_eq!(
        (
            h.num_ref_idx_l0_active_minus1,
            h.num_ref_idx_l1_active_minus1
        ),
        (1, 0)
    );
    assert!(!h.mvd_l1_zero_flag && h.cabac_init_flag);
    assert!(!h.collocated_from_l0_flag);
    assert_eq!(h.collocated_ref_idx, 0);
    let t = h.pred_weight_table.as_ref().unwrap();
    assert_eq!(
        (t.luma_log2_weight_denom, t.delta_chroma_log2_weight_denom),
        (6, -2)
    );
    assert_eq!(t.luma_weight_l0, [64 + 5, 64]);
    assert_eq!(t.luma_offset_l0, [-3, 0]);
    assert_eq!(t.chroma_weight_l0, [[16, 16], [16 - 1, 16 + 4]]);
    assert_eq!(t.chroma_offset_l0, [[0, 0], [2, -5]]);
    assert_eq!(t.luma_weight_l1, [64]);
    assert_eq!(t.chroma_weight_l1, [[16, 17]]);
    assert_eq!(t.chroma_offset_l1, [[0, 1]]);
    assert_eq!(h.five_minus_max_num_merge_cand, 4);
    assert_eq!(
        (h.slice_qp_delta, h.slice_cb_qp_offset, h.slice_cr_qp_offset),
        (2, -12, 12)
    );
    assert!(h.cu_chroma_qp_offset_enabled_flag);
    assert!(h.deblocking_filter_override_flag && !h.slice_deblocking_filter_disabled_flag);
    assert_eq!((h.slice_beta_offset_div2, h.slice_tc_offset_div2), (-6, 6));
    assert!(h.slice_loop_filter_across_slices_enabled_flag);
}

/// ChromaArrayType 0 (monochrome): no slice_sao_chroma_flag, and pred_weight_table() has no
/// delta_chroma_log2_weight_denom or chroma flags.
#[test]
fn monochrome_slices_have_no_chroma_fields() {
    let sps = SpsCfg {
        chroma_format_idc: 0,
        st_rps: vec![explicit(&[(0, true)], &[])],
        sao: true,
        ..SpsCfg::default()
    };
    let pps = PpsCfg {
        weighted_pred: true,
        ..PpsCfg::default()
    };
    let mut w = trail_slice(1, 3); // P
    w.flag(true); // RPS from the SPS
    w.flag(true); // slice_sao_luma_flag only
    w.flag(false); // no override: l0 1 ref
    w.ue(3).flag(true).se(-2).se(9); // denom 3, luma flag, delta weight, offset
    w.ue(0).se(1);
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert!(h.slice_sao_luma_flag && !h.slice_sao_chroma_flag);
    let t = h.pred_weight_table.as_ref().unwrap();
    assert_eq!(t.luma_weight_l0, [8 - 2]);
    assert_eq!(t.luma_offset_l0, [9]);
    assert_eq!(t.chroma_weight_l0, [[1, 1]]);
    assert_eq!(h.slice_qp_delta, 1);
}

/// P slice with one reference from the SPS up to slice_qp_delta 0, for the filter fields after it.
fn p_slice_to_qp_delta() -> BitWriter {
    let mut w = trail_slice(1, 3);
    w.flag(true); // RPS from the SPS
    w.flag(false); // no override: l0 1 ref
    w.ue(0).se(0); // five_minus_max_num_merge_cand, slice_qp_delta
    w
}

/// slice_deblocking_filter_disabled_flag 1 under an override: slice_beta_offset_div2 and
/// slice_tc_offset_div2 are absent and inferred from the PPS (7.4.7.1), not left 0.
#[test]
fn absent_slice_deblocking_offsets_are_inferred_from_the_pps() {
    let sps = SpsCfg {
        st_rps: vec![explicit(&[(0, true)], &[])],
        ..SpsCfg::default()
    };
    let pps = PpsCfg {
        deblocking_override_enabled: true,
        deblocking_offsets: (-3, 4),
        ..PpsCfg::default()
    };
    let mut w = p_slice_to_qp_delta();
    w.flag(true).flag(true); // override, disabled: no offsets
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert!(h.deblocking_filter_override_flag && h.slice_deblocking_filter_disabled_flag);
    assert_eq!((h.slice_beta_offset_div2, h.slice_tc_offset_div2), (-3, 4));

    let mut w = p_slice_to_qp_delta();
    w.flag(false); // no override: the PPS values
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert!(!h.slice_deblocking_filter_disabled_flag);
    assert_eq!((h.slice_beta_offset_div2, h.slice_tc_offset_div2), (-3, 4));

    let mut w = p_slice_to_qp_delta();
    w.flag(true).flag(false).se(5).se(-6); // override with coded offsets
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert_eq!((h.slice_beta_offset_div2, h.slice_tc_offset_div2), (5, -6));
}

/// slice_loop_filter_across_slices_enabled_flag is coded only when the PPS flag is set and SAO
/// or deblocking is on; when absent it is inferred equal to
/// pps_loop_filter_across_slices_enabled_flag (7.4.7.1), not left 0.
#[test]
fn absent_slice_loop_filter_across_slices_flag_is_inferred_from_the_pps() {
    let sps = SpsCfg {
        st_rps: vec![explicit(&[(0, true)], &[])],
        ..SpsCfg::default()
    };
    // PPS flag 1, deblocking disabled in the PPS and no SAO: the slice flag is absent.
    let pps = PpsCfg {
        loop_filter_across_slices: true,
        deblocking_disabled: true,
        ..PpsCfg::default()
    };
    let mut w = p_slice_to_qp_delta();
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert!(h.slice_deblocking_filter_disabled_flag);
    assert!(h.slice_loop_filter_across_slices_enabled_flag);

    // Deblocking on: the flag is coded, 0 here.
    let pps = PpsCfg {
        loop_filter_across_slices: true,
        ..PpsCfg::default()
    };
    let mut w = p_slice_to_qp_delta();
    w.flag(false);
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert!(!h.slice_loop_filter_across_slices_enabled_flag);

    // PPS flag 0: absent and 0.
    let mut w = p_slice_to_qp_delta();
    let h = header(&sps, &PpsCfg::default(), NalUnitType::TrailR, &mut w).unwrap();
    assert!(!h.slice_loop_filter_across_slices_enabled_flag);
}

/// collocated_ref_idx: read when the collocated list has more than one picture, and at most
/// num_ref_idx_lX_active_minus1 of that list.
#[test]
fn collocated_ref_idx_follows_the_collocated_list() {
    let sps = SpsCfg {
        st_rps: vec![explicit(&[(0, true), (0, true)], &[])],
        temporal_mvp: true,
        ..SpsCfg::default()
    };
    let p_slice = |col: u64| {
        let mut w = trail_slice(1, 3);
        w.flag(true).flag(true); // RPS from the SPS, temporal MVP
        w.flag(true).ue(1); // l0: 2 refs
        w.ue(col).ue(0).se(0);
        w
    };
    let h = header(
        &sps,
        &PpsCfg::default(),
        NalUnitType::TrailR,
        &mut p_slice(1),
    )
    .unwrap();
    assert!(h.collocated_from_l0_flag);
    assert_eq!(h.collocated_ref_idx, 1);
    rejects(
        header(
            &sps,
            &PpsCfg::default(),
            NalUnitType::TrailR,
            &mut p_slice(2),
        ),
        "collocated_ref_idx",
        "2",
    );
}

#[test]
fn slice_header_value_ranges_are_checked() {
    let sps = sps_sets(1);
    let i_slice = |qp: i64| {
        let mut w = trail_slice(2, 1);
        w.flag(true).se(qp);
        w
    };
    let parse = |pps: &PpsCfg, w: &mut BitWriter| header(&sps, pps, NalUnitType::TrailR, w);
    // SliceQpY = 26 + slice_qp_delta: 0..=51 at 8 bits
    assert_eq!(
        parse(&PpsCfg::default(), &mut i_slice(25))
            .unwrap()
            .slice_qp_delta,
        25
    );
    assert_eq!(
        parse(&PpsCfg::default(), &mut i_slice(-26))
            .unwrap()
            .slice_qp_delta,
        -26
    );
    rejects(
        parse(&PpsCfg::default(), &mut i_slice(26)),
        "slice_qp_delta",
        "26",
    );
    rejects(
        parse(&PpsCfg::default(), &mut i_slice(-27)),
        "slice_qp_delta",
        "-27",
    );
    rejects(
        parse(&PpsCfg::default(), &mut i_slice(200)),
        "slice_qp_delta",
        "200",
    );

    let chroma = PpsCfg {
        slice_chroma_qp_offsets: true,
        ..PpsCfg::default()
    };
    let mut w = i_slice(0);
    w.se(13).se(0);
    rejects(parse(&chroma, &mut w), "slice_cb_qp_offset", "13");
    let mut w = i_slice(0);
    w.se(0).se(-13);
    rejects(parse(&chroma, &mut w), "slice_cr_qp_offset", "-13");

    let deblock = PpsCfg {
        deblocking_override_enabled: true,
        ..PpsCfg::default()
    };
    let mut w = i_slice(0);
    w.flag(true).flag(false).se(7).se(0);
    rejects(parse(&deblock, &mut w), "slice_beta_offset_div2", "7");
    let mut w = i_slice(0);
    w.flag(true).flag(false).se(0).se(-7);
    rejects(parse(&deblock, &mut w), "slice_tc_offset_div2", "-7");

    // num_ref_idx_l0_active_minus1 0..=14, five_minus_max_num_merge_cand 0..=4
    let p_slice = |refs: u64, five: u64| {
        let mut w = trail_slice(1, 1);
        w.flag(true).flag(true).ue(refs).ue(five).se(0);
        w
    };
    assert!(parse(&PpsCfg::default(), &mut p_slice(14, 4)).is_ok());
    rejects(
        parse(&PpsCfg::default(), &mut p_slice(15, 0)),
        "num_ref_idx_l0_active_minus1",
        "15",
    );
    rejects(
        parse(&PpsCfg::default(), &mut p_slice(0, 5)),
        "five_minus_max_num_merge_cand",
        "5",
    );

    // luma_log2_weight_denom 0..=7, ChromaLog2WeightDenom 0..=7
    let weighted = PpsCfg {
        weighted_pred: true,
        ..PpsCfg::default()
    };
    let wp = |denom: u64, chroma_delta: i64| {
        let mut w = trail_slice(1, 1);
        w.flag(true).flag(false).ue(denom).se(chroma_delta);
        w.flag(false).flag(false).ue(0).se(0);
        w
    };
    assert!(parse(&weighted, &mut wp(7, -7)).is_ok());
    rejects(
        parse(&weighted, &mut wp(8, 0)),
        "luma_log2_weight_denom",
        "8",
    );
    rejects(
        parse(&weighted, &mut wp(7, 1)),
        "delta_chroma_log2_weight_denom",
        "1",
    );
    rejects(
        parse(&weighted, &mut wp(2, -3)),
        "delta_chroma_log2_weight_denom",
        "-3",
    );

    // slice_pic_parameter_set_id 0..=63: 64 is not PPS 0 cut to u8
    let mut w = BitWriter::default();
    w.flag(true).ue(64).ue(2).u(8, 1).flag(true).se(0);
    rejects(
        parse(&PpsCfg::default(), &mut w),
        "slice_pic_parameter_set_id",
        "64",
    );
}

/// slice_segment_header_extension_length bytes follow the entry points and are skipped.
#[test]
fn slice_segment_header_extension_is_skipped() {
    let pps = PpsCfg {
        header_extension: true,
        ..PpsCfg::default()
    };
    let ext = |len: u64| {
        let mut w = trail_slice(2, 1);
        w.flag(true).se(0).ue(len);
        for _ in 0..len.min(300) {
            w.u(8, 0xA5);
        }
        w
    };
    let h = header(&sps_sets(1), &pps, NalUnitType::TrailR, &mut ext(256)).unwrap();
    assert_eq!(h.slice_segment_header_extension_length, 256);
    rejects(
        header(&sps_sets(1), &pps, NalUnitType::TrailR, &mut ext(257)),
        "slice_segment_header_extension_length",
        "257",
    );
    // the data bytes must be there
    let mut short = trail_slice(2, 1);
    short.flag(true).se(0).ue(4).u(8, 1);
    assert!(header(&sps_sets(1), &pps, NalUnitType::TrailR, &mut short).is_err());
}

/// num_entry_point_offsets 0: no offset_len_minus1, the extension length comes next.
#[test]
fn zero_entry_points_have_no_offset_length() {
    let pps = PpsCfg {
        header_extension: true,
        entropy_sync: true,
        ..PpsCfg::default()
    };
    let mut w = BitWriter::default();
    w.flag(true).flag(false).ue(0).ue(2).se(0); // IDR I slice, slice_qp_delta 0
    w.ue(0).ue(2).u(8, 0x11).u(8, 0x22); // no entry points, 2 extension bytes
    let h = header(&SpsCfg::default(), &pps, NalUnitType::IdrNLp, &mut w).unwrap();
    assert_eq!(h.num_entry_point_offsets, 0);
    assert_eq!(h.slice_segment_header_extension_length, 2);
}

/// ref_pic_lists_modification() is only present when NumPicTotalCurr > 1: here the RPS has one
/// picture used by the current one and one that is not (NumPicTotalCurr 1, not NumDeltaPocs 2).
#[test]
fn no_list_modification_with_one_picture_used_by_the_current_one() {
    let sps = SpsCfg {
        st_rps: vec![explicit(&[(0, true), (0, false)], &[])],
        ..SpsCfg::default()
    };
    let pps = PpsCfg {
        lists_modification: true,
        ..PpsCfg::default()
    };
    let mut w = trail_slice(1, 3);
    w.flag(true).flag(false).ue(2).se(-1); // RPS from the SPS, no override, five_minus 2, qp
    let h = header(&sps, &pps, NalUnitType::TrailR, &mut w).unwrap();
    assert_eq!(h.num_pic_total_curr, 1);
    assert!(h.ref_pic_list_modification.is_none());
    assert_eq!((h.five_minus_max_num_merge_cand, h.slice_qp_delta), (2, -1));
}

/// separate_colour_plane_flag: ChromaArrayType 0 although chroma_format_idc is 3, and the slice
/// carries colour_plane_id.
#[test]
fn separate_colour_planes_have_colour_plane_id_and_no_chroma_sao() {
    let sps = SpsCfg {
        chroma_format_idc: 3,
        separate_colour_plane: true,
        st_rps: vec![explicit(&[(0, true)], &[])],
        sao: true,
        ..SpsCfg::default()
    };
    let mut w = BitWriter::default();
    w.flag(true).ue(0).ue(2).u(2, 2).u(8, 5); // first, pps, I, colour_plane_id 2, lsb
    w.flag(true).flag(true).se(4); // RPS from the SPS, SAO luma only, qp
    let h = header(&sps, &PpsCfg::default(), NalUnitType::TrailR, &mut w).unwrap();
    assert_eq!(h.colour_plane_id, 2);
    assert_eq!(h.slice_pic_order_cnt_lsb, 5);
    assert!(h.slice_sao_luma_flag && !h.slice_sao_chroma_flag);
    assert_eq!(h.slice_qp_delta, 4);
}

/// pps_range_extension(): chroma_qp_offset_list_len_minus1 0..=5 (7.4.3.3.2).
#[test]
fn pps_range_extension_chroma_qp_offset_list_length_is_checked() {
    for len_minus1 in [0, 5] {
        let pps = parse_pps(&pps_rbsp(&PpsCfg {
            chroma_qp_offset_list: Some(len_minus1),
            ..PpsCfg::default()
        }))
        .unwrap();
        assert!(pps.pps_range_extension_flag && pps.chroma_qp_offset_list_enabled_flag);
    }
    rejects(
        parse_pps(&pps_rbsp(&PpsCfg {
            chroma_qp_offset_list: Some(6),
            ..PpsCfg::default()
        })),
        "chroma_qp_offset_list_len_minus1",
        "6",
    );
}

// ---------------------------------------------------------------------------
// extract_annex_b_frames reads slice headers like parse_hevc (#850)
// ---------------------------------------------------------------------------

/// SPS (MaxPicOrderCntLsb 2^16), PPS, IDR, then one TRAIL_R I slice per `lsbs` entry with an
/// empty slice-coded RPS.
fn trail_stream(lsbs: &[u64]) -> Vec<u8> {
    let sps = SpsCfg {
        log2_max_poc_lsb_minus4: 12,
        ..SpsCfg::default()
    };
    let mut out = annexb_nal(33, 0, &sps_rbsp(&sps));
    out.extend(annexb_nal(34, 0, &pps_rbsp(&PpsCfg::default())));
    let mut idr = BitWriter::default();
    idr.flag(true).flag(false).ue(0).ue(2).se(0);
    out.extend(annexb_nal(19, 0, &idr.finish()));
    for &lsb in lsbs {
        let mut w = BitWriter::default();
        w.flag(true).ue(0).ue(2).u(16, lsb);
        w.flag(false).ue(0).ue(0); // slice-coded st_ref_pic_set(0): empty
        w.se(0);
        out.extend(annexb_nal(1, 0, &w.finish()));
    }
    out
}

/// The #850 reproduction: log2_max_pic_order_cnt_lsb 16, TRAIL_R with lsb 5. parse_hevc said POC
/// 5, extract_annex_b_frames 0 (it skipped one byte of the 2-byte NAL header).
#[test]
fn frame_extraction_reads_the_poc_parse_hevc_reads() {
    let data = trail_stream(&[5]);
    let parsed = parse_hevc(&data).unwrap();
    let pocs: Vec<_> = parsed.slices.iter().map(|s| s.poc).collect();
    assert_eq!(pocs, [0, 5]);
    let frames = extract_annex_b_frames(&data).unwrap();
    let got: Vec<_> = frames.iter().map(|f| (f.poc, f.frame_num)).collect();
    assert_eq!(got, [(0, 0), (5, 5)]);
}

/// Slice headers whose RBSP has two zero bytes followed by a byte <= 3 get an emulation
/// prevention byte in the NAL unit: frame extraction must read the header without it.
#[test]
fn frame_extraction_removes_emulation_prevention_bytes() {
    // lsb 0..1024: the 16-bit lsb after 5 bits of header puts zero bytes in the RBSP
    let lsbs: Vec<u64> = (0..1024).collect();
    let data = trail_stream(&lsbs);
    let escaped = data
        .windows(4)
        .filter(|w| w[..3] == [0, 0, 3] && w[3] <= 3)
        .count();
    assert!(escaped > 0, "no emulation prevention byte in the stream");
    let parsed = parse_hevc(&data).unwrap();
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(frames.len(), parsed.slices.len());
    for (frame, slice) in frames.iter().zip(&parsed.slices) {
        assert_eq!(frame.poc, slice.poc, "frame {}", frame.frame_index);
        assert_eq!(
            frame.frame_num, slice.header.slice_pic_order_cnt_lsb,
            "frame {}",
            frame.frame_index
        );
        let h = frame.slice_header.as_ref().unwrap();
        assert_eq!(
            h.slice_pic_order_cnt_lsb, slice.header.slice_pic_order_cnt_lsb,
            "frame {}",
            frame.frame_index
        );
    }
}

// ---------------------------------------------------------------------------
// prevTid0Pic (#861): 8.3.1
// ---------------------------------------------------------------------------

/// MaxPicOrderCntLsb 16. `pictures`: (nal_unit_type, TemporalId, slice_pic_order_cnt_lsb), I
/// slices with an empty slice-coded RPS (none for IDR).
fn poc_stream(pictures: &[(u8, u8, u64)]) -> Vec<u8> {
    let sps = SpsCfg {
        log2_max_poc_lsb_minus4: 0,
        max_sub_layers_minus1: 1,
        ..SpsCfg::default()
    };
    let mut out = annexb_nal(33, 0, &sps_rbsp(&sps));
    out.extend(annexb_nal(34, 0, &pps_rbsp(&PpsCfg::default())));
    for &(nal_type, tid, lsb) in pictures {
        let mut w = BitWriter::default();
        w.flag(true);
        if (16..=23).contains(&nal_type) {
            w.flag(false);
        }
        w.ue(0).ue(2);
        if nal_type != 19 && nal_type != 20 {
            w.u(4, lsb).flag(false).ue(0).ue(0);
        }
        w.se(0);
        out.extend(annexb_nal(nal_type, tid, &w.finish()));
    }
    out
}

fn stream_pocs(pictures: &[(u8, u8, u64)]) -> Vec<i32> {
    parse_hevc(&poc_stream(pictures))
        .unwrap()
        .slices
        .iter()
        .map(|s| s.poc)
        .collect()
}

/// prevTid0Pic is the previous picture with TemporalId 0 that is not RASL, RADL or a sub-layer
/// non-reference picture. Here the last picture (lsb 15) must unwrap against POC 8 (+7, msb 0),
/// not against the picture with lsb 1 just before it (+14 would wrap to msb -16, POC -1).
#[test]
fn poc_unwraps_against_prev_tid0_pic_only() {
    // TSA_R with TemporalId 1: a reference picture, but not TemporalId 0
    assert_eq!(
        stream_pocs(&[(19, 0, 0), (1, 0, 8), (3, 1, 1), (1, 0, 15)]),
        [0, 8, 1, 15]
    );
    // RADL_R and RASL_R with TemporalId 0 (leading pictures of the CRA at 8)
    for leading in [7, 9] {
        assert_eq!(
            stream_pocs(&[(19, 0, 0), (21, 0, 8), (leading, 0, 1), (1, 0, 15)]),
            [0, 8, 1, 15],
            "nal_unit_type {leading}"
        );
    }
    // TRAIL_R with TemporalId 0 is prevTid0Pic: lsb 15 after lsb 1 wraps back to -1
    assert_eq!(
        stream_pocs(&[(19, 0, 0), (1, 0, 8), (1, 0, 1), (1, 0, 15)]),
        [0, 8, 1, -1]
    );
    // sub-layer non-reference pictures (TRAIL_N, TSA_N, STSA_N) never are
    for slnr in [0, 2, 4] {
        assert_eq!(
            stream_pocs(&[(19, 0, 0), (1, 0, 8), (slnr, 0, 1), (1, 0, 15)]),
            [0, 8, 1, 15],
            "nal_unit_type {slnr}"
        );
    }
}

/// Forward wrap: from prevTid0Pic lsb 14 to lsb 2 is +4, PicOrderCntMsb + 16.
#[test]
fn poc_wraps_forward_and_backward() {
    assert_eq!(
        stream_pocs(&[(19, 0, 0), (1, 0, 6), (1, 0, 14), (1, 0, 2), (1, 0, 10)]),
        [0, 6, 14, 18, 26]
    );
    // exactly half of MaxPicOrderCntLsb: -8 wraps (>=), +8 does not (>)
    assert_eq!(
        stream_pocs(&[(19, 0, 0), (1, 0, 6), (1, 0, 10), (1, 0, 2)]),
        [0, 6, 10, 18]
    );
    assert_eq!(
        stream_pocs(&[(19, 0, 0), (1, 0, 2), (1, 0, 10)]),
        [0, 2, 10]
    );
    // the first picture of a stream that is not IRAP unwraps against 0 (no prevTid0Pic)
    assert_eq!(stream_pocs(&[(1, 0, 12), (1, 0, 2)]), [-4, 2]);
}

/// Every slice segment of a picture has the picture's POC, computed from its first segment.
#[test]
fn the_slice_segments_of_a_picture_share_its_poc() {
    let s = parse_hevc(&dependent_segments_stream()).unwrap();
    assert!(s.slices.iter().all(|p| p.poc == 0));
}

/// A picture whose first segment does not parse: its next segment gets a POC of its own, not
/// the previous picture's.
#[test]
fn a_segment_after_a_lost_first_segment_does_not_take_the_previous_poc() {
    let sps = SpsCfg {
        log2_ctb: 5,
        log2_max_poc_lsb_minus4: 0,
        ..SpsCfg::default()
    };
    let mut out = annexb_nal(33, 0, &sps_rbsp(&sps));
    out.extend(annexb_nal(34, 0, &pps_rbsp(&PpsCfg::default())));
    let mut idr = BitWriter::default();
    idr.flag(true).flag(false).ue(0).ue(2).se(0);
    out.extend(annexb_nal(19, 0, &idr.finish()));
    let mut lost = BitWriter::default();
    lost.flag(true)
        .ue(1)
        .ue(2)
        .u(4, 5)
        .flag(false)
        .ue(0)
        .ue(0)
        .se(0); // PPS 1: not present
    out.extend(annexb_nal(1, 0, &lost.finish()));
    let mut second = BitWriter::default();
    second.flag(false).ue(0).u(2, 2).ue(2).u(4, 5); // address 2, I, lsb 5
    second.flag(false).ue(0).ue(0).se(0);
    out.extend(annexb_nal(1, 0, &second.finish()));
    let s = parse_hevc(&out).unwrap();
    let got: Vec<_> = s
        .slices
        .iter()
        .map(|p| (p.header.slice_segment_address, p.poc))
        .collect();
    assert_eq!(got, [(0, 0), (2, 5)]);
}

// ---------------------------------------------------------------------------
// #648 refactor pins: tile fields and frame grouping at an IDR boundary
// ---------------------------------------------------------------------------

/// tiles_enabled_flag with uniform_spacing_flag 0: column_width_minus1[] and
/// row_height_minus1[] are read in order, then loop_filter_across_tiles_enabled_flag, and the
/// fields after the tile block line up.
#[test]
fn non_uniform_tile_sizes_are_read_and_the_fields_after_them_line_up() {
    let mut w = BitWriter::default();
    w.ue(0).ue(0); // pps id, sps id
    w.flag(false).flag(false).u(3, 0); // dependent slices, output flag, extra bits
    w.flag(false).flag(false); // sign data hiding, cabac init present
    w.ue(0).ue(0).se(0); // num_ref_idx defaults, init_qp_minus26
    w.flag(false).flag(false).flag(false); // constrained intra, transform skip, cu qp delta
    w.se(0).se(0).flag(false); // cb/cr qp offset, slice chroma qp offsets
    w.flag(false).flag(false).flag(false); // weighted pred/bipred, transquant bypass
    w.flag(true).flag(false); // tiles_enabled_flag, entropy_coding_sync_enabled_flag
    w.ue(2).ue(1).flag(false); // num_tile_columns_minus1, num_tile_rows_minus1, uniform
    w.ue(3).ue(5); // column_width_minus1[0..2]
    w.ue(7); // row_height_minus1[0]
    w.flag(true); // loop_filter_across_tiles_enabled_flag
    w.flag(true).flag(false).flag(false); // across slices, deblocking control, scaling list
    w.flag(true).ue(2).flag(true).flag(false); // lists mod, merge level, header ext, extension
    let pps = parse_pps(&w.finish()).expect("PPS");
    let tiles = pps.tile_config.as_ref().expect("tile_config");
    assert_eq!(
        (
            tiles.num_tile_columns_minus1,
            tiles.num_tile_rows_minus1,
            tiles.uniform_spacing_flag
        ),
        (2, 1, false)
    );
    assert_eq!(tiles.column_width_minus1, [3, 5]);
    assert_eq!(tiles.row_height_minus1, [7]);
    assert!(pps.loop_filter_across_tiles_enabled_flag);
    assert!(pps.pps_loop_filter_across_slices_enabled_flag);
    assert!(pps.lists_modification_present_flag);
    assert_eq!(pps.log2_parallel_merge_level_minus2, 2);
    assert!(pps.slice_segment_header_extension_present_flag);
    assert!(!pps.pps_extension_present_flag);
}

/// extract_annex_b_frames starts a new frame when a slice segment's IDR-ness differs from the
/// frame being collected, even when its first_slice_segment_in_pic_flag is 0.
#[test]
fn frame_grouping_splits_at_an_idr_change_without_first_slice_flag() {
    let mut data = annexb_nal(1, 0, &[0x80]); // TRAIL_R, first_slice_segment_in_pic_flag 1
    data.extend(annexb_nal(19, 0, &[0x40])); // IDR_W_RADL, flag 0
    data.extend(annexb_nal(1, 0, &[0x40])); // TRAIL_R, flag 0
    let frames = extract_annex_b_frames(&data).expect("frames");
    let idr: Vec<bool> = frames.iter().map(|f| f.is_idr).collect();
    assert_eq!(idr, [false, true, false]);
}

// ---------------------------------------------------------------------------
// U18 (#792, #911): header branches no clip reaches
// ---------------------------------------------------------------------------

/// IDR I slice of PPS 0 with the given entry points (tiles or WPP), offsets 1 bit wide.
fn idr_slice_with_entry_points(n: u64) -> BitWriter {
    let mut w = BitWriter::default();
    w.flag(true).flag(false).ue(0).ue(2).se(0); // first, no_output, pps, I, qp delta
    w.flag(true); // slice_loop_filter_across_slices_enabled_flag
    w.ue(n);
    if n > 0 {
        w.ue(0); // offset_len_minus1: 1 bit
        for i in 0..n {
            w.flag(i % 2 == 1);
        }
    }
    w
}

/// Uniformly spaced tiles have no column / row sizes, and a slice of a tiled picture reads
/// entry points like one with WPP; at most 1000 of them.
#[test]
fn tiled_pictures_read_entry_points_and_uniform_tiles_have_no_sizes() {
    let pps = PpsCfg {
        tiles: Some((1, 2)),
        loop_filter_across_slices: true,
        ..PpsCfg::default()
    };
    let parsed = parse_pps(&pps_rbsp(&pps)).unwrap();
    let tiles = parsed.tile_config.as_ref().unwrap();
    assert!(tiles.uniform_spacing_flag);
    assert_eq!(
        (tiles.num_tile_columns_minus1, tiles.num_tile_rows_minus1),
        (1, 2)
    );
    assert!(tiles.column_width_minus1.is_empty() && tiles.row_height_minus1.is_empty());
    assert!(!parsed.loop_filter_across_tiles_enabled_flag);
    assert!(parsed.pps_loop_filter_across_slices_enabled_flag);

    let s = SpsCfg::default();
    let h = header(
        &s,
        &pps,
        NalUnitType::IdrNLp,
        &mut idr_slice_with_entry_points(3),
    )
    .unwrap();
    assert!(h.slice_loop_filter_across_slices_enabled_flag);
    assert_eq!(h.num_entry_point_offsets, 3);
    assert_eq!(h.entry_point_offset_minus1, [0, 1, 0]);
    let h = header(
        &s,
        &pps,
        NalUnitType::IdrNLp,
        &mut idr_slice_with_entry_points(0),
    )
    .unwrap();
    assert!(h.entry_point_offset_minus1.is_empty());
    let h = header(
        &s,
        &pps,
        NalUnitType::IdrNLp,
        &mut idr_slice_with_entry_points(1000),
    )
    .unwrap();
    assert_eq!(h.entry_point_offset_minus1.len(), 1000);
    rejects(
        header(
            &s,
            &pps,
            NalUnitType::IdrNLp,
            &mut idr_slice_with_entry_points(1001),
        ),
        "Entry point offsets",
        "1001",
    );
}

/// pps_deblocking_filter_disabled_flag 1: no pps_beta / pps_tc offsets (7.3.2.3.1). A slice
/// without deblocking_filter_override_flag takes the PPS values; one with it and
/// slice_deblocking_filter_disabled_flag 1 has no offsets either. Without SAO and with
/// deblocking off, slice_loop_filter_across_slices_enabled_flag is not coded and takes the PPS
/// flag (1 here); SAO chroma alone is enough to code it (0 here).
#[test]
fn disabled_deblocking_has_no_offsets_in_the_pps_or_the_slice() {
    let pps = PpsCfg {
        deblocking_override_enabled: true,
        deblocking_disabled: true,
        loop_filter_across_slices: true,
        lists_modification: true,
        ..PpsCfg::default()
    };
    let parsed = parse_pps(&pps_rbsp(&pps)).unwrap();
    assert!(parsed.deblocking_filter_override_enabled_flag);
    assert!(parsed.pps_deblocking_filter_disabled_flag);
    assert_eq!(
        (parsed.pps_beta_offset_div2, parsed.pps_tc_offset_div2),
        (0, 0)
    );
    assert!(
        parsed.lists_modification_present_flag,
        "the fields after line up"
    );

    let s = SpsCfg {
        sao: true,
        ..SpsCfg::default()
    };
    let idr = |sao: (bool, bool), override_flag: Option<bool>| {
        let mut w = BitWriter::default();
        w.flag(true).flag(false).ue(0).ue(2); // first, no_output, pps, I
        w.flag(sao.0).flag(sao.1).se(3);
        match override_flag {
            Some(disabled) => {
                w.flag(true).flag(disabled);
                if !disabled {
                    w.se(-2).se(4);
                }
            }
            None => {
                w.flag(false);
            }
        }
        w.flag(false); // slice_loop_filter_across_slices_enabled_flag, if coded
        w
    };
    // Inherited from the PPS: disabled, so without SAO the loop filter flag is not coded and is
    // inferred from the PPS.
    let h = header(
        &s,
        &pps,
        NalUnitType::IdrNLp,
        &mut idr((false, false), None),
    )
    .unwrap();
    assert!(h.slice_deblocking_filter_disabled_flag && !h.deblocking_filter_override_flag);
    assert!(h.slice_loop_filter_across_slices_enabled_flag);
    // Overridden, still disabled: no beta / tc.
    let h = header(
        &s,
        &pps,
        NalUnitType::IdrNLp,
        &mut idr((false, false), Some(true)),
    )
    .unwrap();
    assert!(h.deblocking_filter_override_flag && h.slice_deblocking_filter_disabled_flag);
    assert_eq!((h.slice_beta_offset_div2, h.slice_tc_offset_div2), (0, 0));
    assert!(h.slice_loop_filter_across_slices_enabled_flag);
    // Overridden and enabled: beta / tc, and the loop filter flag.
    let h = header(
        &s,
        &pps,
        NalUnitType::IdrNLp,
        &mut idr((false, false), Some(false)),
    )
    .unwrap();
    assert_eq!((h.slice_beta_offset_div2, h.slice_tc_offset_div2), (-2, 4));
    assert!(!h.slice_loop_filter_across_slices_enabled_flag);
    // SAO chroma only, deblocking disabled: the loop filter flag is coded.
    for sao in [(false, true), (true, false)] {
        let h = header(&s, &pps, NalUnitType::IdrNLp, &mut idr(sao, Some(true))).unwrap();
        assert_eq!((h.slice_sao_luma_flag, h.slice_sao_chroma_flag), sao);
        assert!(!h.slice_loop_filter_across_slices_enabled_flag, "{sao:?}");
    }
}

/// num_extra_slice_header_bits come before slice_type and pic_output_flag after it
/// (output_flag_present_flag).
#[test]
fn extra_slice_header_bits_and_pic_output_flag_are_read_in_place() {
    let pps = PpsCfg {
        num_extra_slice_header_bits: 3,
        output_flag_present: true,
        ..PpsCfg::default()
    };
    for output in [false, true] {
        let mut w = BitWriter::default();
        w.flag(true).flag(false).ue(0); // first, no_output, pps
        w.u(3, 0b101).ue(2).flag(output).se(-4); // extra bits, I, pic_output_flag, qp delta
        let h = header(&SpsCfg::default(), &pps, NalUnitType::IdrNLp, &mut w).unwrap();
        assert_eq!(h.slice_type, SliceType::I);
        assert_eq!(h.pic_output_flag, output);
        assert_eq!(h.slice_qp_delta, -4);
    }
    // Without the flag pic_output_flag is inferred to be 1.
    let mut w = BitWriter::default();
    w.flag(true).flag(false).ue(0).ue(2).se(0);
    let h = header(
        &SpsCfg::default(),
        &PpsCfg::default(),
        NalUnitType::IdrNLp,
        &mut w,
    )
    .unwrap();
    assert!(h.pic_output_flag);
}

/// slice_type is 0..=2 (Table 7-7).
#[test]
fn slice_type_above_2_is_rejected() {
    for (slice_type, ok) in [(2u64, true), (3, false), (9, false)] {
        let mut w = BitWriter::default();
        w.flag(true).flag(false).ue(0).ue(slice_type).se(0);
        let r = header(
            &SpsCfg::default(),
            &PpsCfg::default(),
            NalUnitType::IdrNLp,
            &mut w,
        );
        if ok {
            assert!(r.is_ok(), "{slice_type}");
        } else {
            rejects(r, "Invalid slice type", &slice_type.to_string());
        }
    }
}

/// pred_weight_table() is in a P slice with weighted_pred_flag and in a B slice with
/// weighted_bipred_flag, never the other way round.
#[test]
fn weighted_prediction_flags_apply_to_their_own_slice_type() {
    let s = SpsCfg {
        st_rps: vec![explicit(&[(0, true)], &[(0, true)])],
        ..SpsCfg::default()
    };
    for (weighted_pred, weighted_bipred) in [(true, false), (false, true)] {
        let pps = PpsCfg {
            weighted_pred,
            weighted_bipred,
            ..PpsCfg::default()
        };
        for (slice_type, b) in [(0u64, true), (1, false)] {
            let mut w = trail_slice(slice_type, 1);
            w.flag(true).flag(false); // RPS from the SPS, no override
            if b {
                w.flag(false); // mvd_l1_zero_flag
            }
            let table = (b && weighted_bipred) || (!b && weighted_pred);
            if table {
                w.ue(0).se(0); // denominators
                w.flag(false).flag(false); // l0 luma, chroma flags
                if b {
                    w.flag(false).flag(false);
                }
            }
            w.ue(3).se(5); // five_minus_max_num_merge_cand, slice_qp_delta
            let h = header(&s, &pps, NalUnitType::TrailR, &mut w).unwrap();
            assert_eq!(h.pred_weight_table.is_some(), table, "{weighted_pred} {b}");
            assert_eq!((h.five_minus_max_num_merge_cand, h.slice_qp_delta), (3, 5));
        }
    }
}

/// pic_width / pic_height_in_luma_samples up to 16384 (the parser's cap; the levels go up to
/// 8192 x 4320).
#[test]
fn sps_picture_size_is_capped_at_16384() {
    for (width, height, field) in [
        (16384, 64, None),
        (64, 16384, None),
        (16385, 64, Some("pic_width_in_luma_samples")),
        (64, 16385, Some("pic_height_in_luma_samples")),
    ] {
        let r = parse_sps(&sps_rbsp(&SpsCfg {
            width,
            height,
            ..SpsCfg::default()
        }));
        match field {
            None => {
                let sps = r.unwrap();
                assert_eq!(
                    (
                        sps.pic_width_in_luma_samples,
                        sps.pic_height_in_luma_samples
                    ),
                    (width as u32, height as u32)
                );
            }
            Some(f) => rejects(r, f, "16385"),
        }
    }
}

/// pps_range_extension() reads log2_max_transform_skip_block_size_minus2 only when
/// transform_skip_enabled_flag is set (7.3.2.3.2).
#[test]
fn range_extension_reads_the_transform_skip_size_only_with_transform_skip() {
    for transform_skip in [false, true] {
        for len_minus1 in [0u64, 5] {
            let pps = PpsCfg {
                transform_skip,
                chroma_qp_offset_list: Some(len_minus1),
                ..PpsCfg::default()
            };
            let parsed = parse_pps(&pps_rbsp(&pps))
                .unwrap_or_else(|e| panic!("{transform_skip} {len_minus1}: {e}"));
            assert_eq!(parsed.transform_skip_enabled_flag, transform_skip);
            assert!(parsed.chroma_qp_offset_list_enabled_flag);
        }
        let pps = PpsCfg {
            transform_skip,
            chroma_qp_offset_list: Some(6),
            ..PpsCfg::default()
        };
        rejects(
            parse_pps(&pps_rbsp(&pps)),
            "chroma_qp_offset_list_len_minus1",
            "6",
        );
    }
}

/// 7-61: a predicted S1 picture that lands before the current one (dPoc < 0) goes to S0 only
/// when its use_delta_flag is 1.
#[test]
fn predicted_rps_drops_s1_pictures_moved_into_s0_without_use_delta() {
    for use_delta in [false, true] {
        let sps = SpsCfg {
            st_rps: vec![
                explicit(&[], &[(1, true)]), // S1 {+2}
                RpsSyntax::Inter {
                    delta_idx_minus1: 0,
                    negative: true,
                    abs_delta_rps_minus1: 2, // deltaRps -3
                    flags: vec![(false, use_delta), (true, true)],
                },
            ],
            ..SpsCfg::default()
        };
        let parsed = parse_sps(&sps_rbsp(&sps)).unwrap();
        let s0: &[(i32, bool)] = if use_delta {
            &[(-1, false), (-3, true)]
        } else {
            &[(-3, true)]
        };
        assert_eq!(
            derived(&parsed.st_ref_pic_sets[1]),
            set(s0, &[], true),
            "{use_delta}"
        );
    }
}

// ---------------------------------------------------------------------------
// Overlay grids of a picture with two slices
// ---------------------------------------------------------------------------

/// A 64x64 IDR picture of 32x32 CTBs in two I slices: CTBs 0-1 with SliceQpY 26, CTBs 2-3
/// (slice_segment_address 2) with SliceQpY 31.
fn two_slice_idr_picture() -> (Sps, Vec<bitvue_hevc::NalUnit>) {
    two_slice_idr_picture_with_init_qp(0)
}

/// [`two_slice_idr_picture`] with a PPS init_qp_minus26 (SliceQpY 26 / 31 move by as much).
fn two_slice_idr_picture_with_init_qp(init_qp_minus26: i64) -> (Sps, Vec<bitvue_hevc::NalUnit>) {
    let s = SpsCfg {
        log2_ctb: 5,
        ..SpsCfg::default()
    };
    let mut first = BitWriter::default();
    first.flag(true).flag(false).ue(0).ue(2).se(0);
    let mut second = BitWriter::default();
    second.flag(false).flag(false).ue(0).u(2, 2).ue(2).se(5);
    let mut data = annexb_nal(33, 0, &sps_rbsp(&s));
    let pps = PpsCfg {
        init_qp_minus26,
        ..PpsCfg::default()
    };
    data.extend(annexb_nal(34, 0, &pps_rbsp(&pps)));
    data.extend(annexb_nal(20, 0, &first.finish()));
    data.extend(annexb_nal(20, 0, &second.finish()));
    let sps = parse_sps(&sps_rbsp(&s)).unwrap();
    (sps, bitvue_hevc::parse_nal_units(&data).unwrap())
}

/// Each I slice's CTBs are the ones from its slice_segment_address to the next slice's (#1111):
/// Intra by the slice type (7.4.9.5) and SliceQpY (no cu_qp_delta: 7.4.9.14, 8.6.1). Nothing
/// else is inferred: I slice data is not scanned, so there is no partition block (#1130).
#[test]
fn second_slice_ctbs_take_their_own_qp_1111() {
    let (sps, nals) = two_slice_idr_picture();
    let qp = bitvue_hevc::extract_qp_grid(&nals, &sps).unwrap();
    assert_eq!((qp.grid_w, qp.grid_h), (2, 2));
    assert_eq!(qp.qp, [26, 26, 31, 31]);
    let part = bitvue_hevc::extract_partition_grid(&nals, &sps).unwrap();
    assert!(part.blocks.is_empty());
    let (_, _, _, _, modes) = bitvue_hevc::extract_prediction_mode_grid(&nals, &sps).unwrap();
    assert_eq!(modes, [Some(0); 4]);
    assert_eq!(
        bitvue_hevc::frame_provenance(&nals, &sps),
        bitvue_hevc::Provenance::Scaffold
    );
    // SliceQpY = 26 + init_qp_minus26 + slice_qp_delta
    for init_qp in [-4i64, 3] {
        let (sps, nals) = two_slice_idr_picture_with_init_qp(init_qp);
        let qp = bitvue_hevc::extract_qp_grid(&nals, &sps).unwrap();
        let (a, b) = (26 + init_qp as i16, 31 + init_qp as i16);
        assert_eq!(qp.qp, [a, a, b, b], "{init_qp}");
    }
    // A picture is partitioned into its slices (7.4.7.1): with the second slice gone the first
    // one is taken to run to the end of the picture. The picture stays Scaffold.
    let first_only: Vec<_> = nals[..3].to_vec();
    let qp = bitvue_hevc::extract_qp_grid(&first_only, &sps).unwrap();
    assert_eq!(qp.qp, [26, 26, 26, 26]);
}

// ---------------------------------------------------------------------------
// A CRA picture in two slices
// ---------------------------------------------------------------------------

/// The first picture of the stream is a CRA in two I slices (64x64, CTB 32, slice 2 at
/// address 2): NoRaslOutputFlag 1 and the POC are those of the picture, taken by both slices
/// (8.1.3, 8.3.1 run once per picture).
#[test]
fn every_slice_of_a_cra_picture_has_its_poc_and_no_rasl_output_flag() {
    let s = SpsCfg {
        log2_ctb: 5,
        ..SpsCfg::default()
    };
    let cra_slice = |first: bool| {
        let mut w = BitWriter::default();
        w.flag(first).flag(false).ue(0); // no_output_of_prior_pics_flag, PPS 0
        if !first {
            w.u(2, 2);
        }
        w.ue(2).u(8, 40); // I, slice_pic_order_cnt_lsb 40
        w.flag(false).ue(0).ue(0); // st_ref_pic_set(0): no pictures
        w.se(0);
        w.finish()
    };
    let mut data = annexb_nal(33, 0, &sps_rbsp(&s));
    data.extend(annexb_nal(34, 0, &pps_rbsp(&PpsCfg::default())));
    data.extend(annexb_nal(21, 0, &cra_slice(true)));
    data.extend(annexb_nal(21, 0, &cra_slice(false)));
    let stream = bitvue_hevc::parse_hevc(&data).unwrap();
    assert_eq!(stream.slices.len(), 2);
    for p in &stream.slices {
        assert_eq!((p.poc, p.no_rasl_output_flag), (40, true));
    }
    assert_eq!(stream.slices[1].header.slice_segment_address, 2);
}

bitvue_test_alloc::install!();
