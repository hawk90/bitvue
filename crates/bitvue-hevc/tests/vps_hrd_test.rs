//! vps_timing_info: hrd_layer_set_idx[ i ], cprms_present_flag[ i ] and hrd_parameters( ) of
//! the VPS (H.265 7.3.2.1, 7.4.3.1, E.2.2), and vps_extension_flag after them (#932). Before, the
//! parse stopped at vps_num_hrd_parameters.
//!
//! - x265 clip whose VPS tail `scripts/hevc_vps_hrd.py` rewrote, against FFmpeg 9.1
//!   `trace_headers`: four HRDs (sub-picture NAL + VCL HRD, NAL only, neither, and
//!   cprms_present_flag 0), then vps_extension_flag.
//! - Truncation at every byte of the VPS RBSP: the parse needs exactly the bits up to
//!   vps_extension_flag (the alignment check), on this clip and on the original one.
//! - cprms_present_flag 0 after an HRD with NAL / VCL HRD: the common information, and with it
//!   the sub_layer_hrd_parameters( ) that follow, come from the HRD before (7.4.3.1; FFmpeg 9.1
//!   infers the flags 0 instead).
//! - Range checks: vps_num_layer_sets_minus1, vps_num_hrd_parameters, hrd_layer_set_idx.
//! - Round trip: random layer sets / HRD lists written, parsed, compared field for field.

use bitvue_hevc::vps::{parse_vps, Vps, VpsHrd};
use bitvue_hevc::{parse_hevc, CpbSpec, HevcError, HrdParameters, SubLayerHrd};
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

/// hrd_parameters( common, maxNumSubLayersMinus1 ) from the parsed form: with `common` false
/// the common fields of `h` are the inherited ones and only decide the sub-layer syntax.
fn write_hrd(w: &mut BitWriter, h: &HrdParameters, common: bool) {
    if common {
        w.flag(h.nal_hrd_parameters_present_flag)
            .flag(h.vcl_hrd_parameters_present_flag);
        if h.nal_hrd_parameters_present_flag || h.vcl_hrd_parameters_present_flag {
            w.flag(h.sub_pic_hrd_params_present_flag);
            if h.sub_pic_hrd_params_present_flag {
                w.u(8, h.tick_divisor_minus2.into())
                    .u(5, h.du_cpb_removal_delay_increment_length_minus1.into())
                    .flag(h.sub_pic_cpb_params_in_pic_timing_sei_flag)
                    .u(5, h.dpb_output_delay_du_length_minus1.into());
            }
            w.u(4, h.bit_rate_scale.into())
                .u(4, h.cpb_size_scale.into());
            if h.sub_pic_hrd_params_present_flag {
                w.u(4, h.cpb_size_du_scale.into());
            }
            w.u(5, h.initial_cpb_removal_delay_length_minus1.into())
                .u(5, h.au_cpb_removal_delay_length_minus1.into())
                .u(5, h.dpb_output_delay_length_minus1.into());
        }
    }
    for s in &h.sub_layers {
        w.flag(s.fixed_pic_rate_general_flag);
        if !s.fixed_pic_rate_general_flag {
            w.flag(s.fixed_pic_rate_within_cvs_flag);
        }
        if s.fixed_pic_rate_within_cvs_flag {
            w.ue(s.elemental_duration_in_tc_minus1.unwrap().into());
        } else {
            w.flag(s.low_delay_hrd_flag);
        }
        if !s.low_delay_hrd_flag {
            w.ue(s.cpb_cnt_minus1.into());
        }
        for spec in s.nal.iter().chain(&s.vcl) {
            w.ue(spec.bit_rate_value_minus1.into())
                .ue(spec.cpb_size_value_minus1.into());
            if h.sub_pic_hrd_params_present_flag {
                w.ue(spec.cpb_size_du_value_minus1.unwrap().into())
                    .ue(spec.bit_rate_du_value_minus1.unwrap().into());
            }
            w.flag(spec.cbr_flag);
        }
    }
}

/// What a test VPS holds after profile_tier_level( ).
#[derive(Clone, Debug)]
struct Spec {
    base_layer_internal: bool,
    max_sub_layers_minus1: u8,
    max_layer_id: u8,
    num_layer_sets_minus1: u64,
    /// None: vps_timing_info_present_flag 0.
    timing: Option<Vec<VpsHrd>>,
    /// Some(n): write n as vps_num_hrd_parameters instead of the list length (range tests).
    num_hrd_override: Option<u64>,
    extension_flag: bool,
}

impl Spec {
    fn new(max_sub_layers_minus1: u8, num_layer_sets_minus1: u64, hrd: Vec<VpsHrd>) -> Self {
        Spec {
            base_layer_internal: true,
            max_sub_layers_minus1,
            max_layer_id: 0,
            num_layer_sets_minus1,
            timing: Some(hrd),
            num_hrd_override: None,
            extension_flag: false,
        }
    }
}

fn vps_rbsp(s: &Spec) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).flag(s.base_layer_internal).flag(true).u(6, 0);
    w.u(3, s.max_sub_layers_minus1.into())
        .flag(true)
        .u(16, 0xFFFF);
    // profile_tier_level( 1, max_sub_layers_minus1 ): Main, level 4, no sub-layer info
    w.u(2, 0)
        .flag(false)
        .u(5, 1)
        .u(32, 0x6000_0000)
        .u(4, 0b1001)
        .u(44, 0);
    w.u(8, 120);
    for _ in 0..s.max_sub_layers_minus1 {
        w.flag(false).flag(false);
    }
    if s.max_sub_layers_minus1 > 0 {
        for _ in s.max_sub_layers_minus1..8 {
            w.u(2, 0);
        }
    }
    w.flag(false).ue(4).ue(2).ue(0); // ordering info for the highest sub-layer only
    w.u(6, s.max_layer_id.into()).ue(s.num_layer_sets_minus1);
    // (past the 1023 limit the parse stops at the count: nothing more to write)
    let sets = if s.num_layer_sets_minus1 > 1023 {
        0
    } else {
        s.num_layer_sets_minus1
    };
    for i in 0..sets * (u64::from(s.max_layer_id) + 1) {
        w.flag(i % 3 == 0);
    }
    w.flag(s.timing.is_some());
    if let Some(hrds) = &s.timing {
        w.u(32, 1001).u(32, 60000).flag(false);
        w.ue(s.num_hrd_override.unwrap_or(hrds.len() as u64));
        for (i, h) in hrds.iter().enumerate() {
            w.ue(h.hrd_layer_set_idx.into());
            if i > 0 {
                w.flag(h.cprms_present_flag);
            }
            write_hrd(&mut w, &h.hrd_parameters, h.cprms_present_flag);
        }
    }
    w.flag(s.extension_flag);
    w.finish()
}

fn rejects(r: Result<Vps, HevcError>, field: &str) {
    match r {
        Err(HevcError::InvalidData(msg)) => assert!(msg.contains(field), "{msg}"),
        other => panic!("{field}: expected InvalidData, got {other:?}"),
    }
}

fn spec(k: u32, sub_pic: bool) -> CpbSpec {
    CpbSpec {
        bit_rate_value_minus1: 10 * k + 9,
        cpb_size_value_minus1: 1000 - k,
        cpb_size_du_value_minus1: sub_pic.then_some(500 - k),
        bit_rate_du_value_minus1: sub_pic.then_some(5 * k),
        cbr_flag: k % 2 == 1,
    }
}

/// A sub-layer with `cnt` + 1 CPBs for each HRD the flags enable.
fn sub_layer(cnt: u32, nal: bool, vcl: bool, sub_pic: bool) -> SubLayerHrd {
    let specs = |on: bool| -> Vec<CpbSpec> {
        if on {
            (0..=cnt).map(|k| spec(k, sub_pic)).collect()
        } else {
            Vec::new()
        }
    };
    SubLayerHrd {
        fixed_pic_rate_general_flag: false,
        fixed_pic_rate_within_cvs_flag: false,
        elemental_duration_in_tc_minus1: None,
        low_delay_hrd_flag: false,
        cpb_cnt_minus1: cnt,
        nal: specs(nal),
        vcl: specs(vcl),
    }
}

// ---------------------------------------------------------------------------
// x265 clip against FFmpeg trace_headers
// ---------------------------------------------------------------------------

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The RBSP of the first VPS NAL unit of a clip (emulation prevention removed, no header).
fn first_vps_rbsp(data: &[u8]) -> Vec<u8> {
    let units = bitvue_hevc::nal::parse_nal_units(data).unwrap();
    let vps = units.iter().find(|u| u.header.nal_unit_type as u8 == 32);
    vps.expect("a VPS").payload.clone()
}

/// The values of `ffmpeg -i hevc_x265_vps_hrd_64x64.hevc -c copy -bsf:v trace_headers -f null -`
/// from vps_num_layer_sets_minus1 (bit 193) to vps_extension_flag (bit 1703).
#[test]
fn x265_vps_hrd_clip_matches_ffmpeg() {
    let data = clip("hevc_x265_vps_hrd_64x64.hevc");
    let stream = parse_hevc(&data).unwrap();
    let vps = stream.vps_map.get(&0).unwrap();

    assert_eq!(vps.vps_max_sub_layers_minus1, 1);
    assert_eq!(vps.vps_num_layer_sets_minus1, 3);
    let t = vps.timing_info.as_ref().unwrap();
    assert_eq!((t.num_units_in_tick, t.time_scale), (1001, 30000));
    assert!(t.poc_proportional_to_timing_flag);
    assert_eq!(t.num_ticks_poc_diff_one_minus1, 0);
    assert_eq!(vps.vps_num_hrd_parameters, 4);
    assert_eq!(vps.hrd.len(), 4);
    assert_eq!(
        vps.hrd
            .iter()
            .map(|h| (h.hrd_layer_set_idx, h.cprms_present_flag))
            .collect::<Vec<_>>(),
        [(0, true), (1, true), (2, true), (3, false)]
    );

    let cpb = |br, cs, du: Option<(u32, u32)>, cbr| CpbSpec {
        bit_rate_value_minus1: br,
        cpb_size_value_minus1: cs,
        cpb_size_du_value_minus1: du.map(|d| d.0),
        bit_rate_du_value_minus1: du.map(|d| d.1),
        cbr_flag: cbr,
    };

    // HRD 0: bits 274..686
    let h0 = &vps.hrd[0].hrd_parameters;
    let want0 = HrdParameters {
        nal_hrd_parameters_present_flag: true,
        vcl_hrd_parameters_present_flag: true,
        sub_pic_hrd_params_present_flag: true,
        tick_divisor_minus2: 23,
        du_cpb_removal_delay_increment_length_minus1: 7,
        sub_pic_cpb_params_in_pic_timing_sei_flag: true,
        dpb_output_delay_du_length_minus1: 9,
        bit_rate_scale: 2,
        cpb_size_scale: 3,
        cpb_size_du_scale: 4,
        initial_cpb_removal_delay_length_minus1: 22,
        au_cpb_removal_delay_length_minus1: 21,
        dpb_output_delay_length_minus1: 20,
        sub_layers: vec![
            SubLayerHrd {
                fixed_pic_rate_general_flag: true,
                fixed_pic_rate_within_cvs_flag: true,
                elemental_duration_in_tc_minus1: Some(0),
                low_delay_hrd_flag: false,
                cpb_cnt_minus1: 1,
                nal: vec![
                    cpb(999, 7999, Some((299, 1)), false),
                    cpb(4999, 1999, Some((0, 399)), true),
                ],
                vcl: vec![
                    cpb(888, 1888, Some((288, 388)), true),
                    cpb(889, 1887, Some((287, 389)), false),
                ],
            },
            SubLayerHrd {
                fixed_pic_rate_general_flag: false,
                fixed_pic_rate_within_cvs_flag: false,
                elemental_duration_in_tc_minus1: None,
                low_delay_hrd_flag: true,
                cpb_cnt_minus1: 0,
                nal: vec![cpb(10, 20, Some((30, 40)), true)],
                vcl: vec![cpb(11, 21, Some((31, 41)), false)],
            },
        ],
    };
    assert_eq!(h0, &want0);

    // HRD 1: bits 687..1668, NAL HRD only; sub-layer 1 has 32 CPBs (k, 1000 - k, cbr k & 1)
    let h1 = &vps.hrd[1].hrd_parameters;
    assert!(h1.nal_hrd_parameters_present_flag);
    assert!(!h1.vcl_hrd_parameters_present_flag && !h1.sub_pic_hrd_params_present_flag);
    assert_eq!((h1.bit_rate_scale, h1.cpb_size_scale), (5, 6));
    assert_eq!(
        (
            h1.initial_cpb_removal_delay_length_minus1,
            h1.au_cpb_removal_delay_length_minus1,
            h1.dpb_output_delay_length_minus1
        ),
        (1, 2, 3)
    );
    assert_eq!(
        h1.sub_layers[0],
        SubLayerHrd {
            fixed_pic_rate_general_flag: false,
            fixed_pic_rate_within_cvs_flag: true,
            elemental_duration_in_tc_minus1: Some(2047),
            low_delay_hrd_flag: false,
            cpb_cnt_minus1: 0,
            nal: vec![cpb(123, 456, None, true)],
            vcl: vec![],
        }
    );
    let s1 = &h1.sub_layers[1];
    assert!(s1.fixed_pic_rate_general_flag && s1.fixed_pic_rate_within_cvs_flag);
    assert_eq!(s1.elemental_duration_in_tc_minus1, Some(5));
    assert_eq!(s1.cpb_cnt_minus1, 31);
    let want: Vec<CpbSpec> = (0..32)
        .map(|k| cpb(k, 1000 - k, None, k & 1 == 1))
        .collect();
    assert_eq!(s1.nal, want);
    assert!(s1.vcl.is_empty());

    // HRD 2: bits 1669..1680, neither HRD: the lengths keep their inferred 23
    let h2 = &vps.hrd[2].hrd_parameters;
    assert_eq!(
        h2,
        &HrdParameters {
            sub_layers: vec![
                SubLayerHrd {
                    fixed_pic_rate_general_flag: true,
                    fixed_pic_rate_within_cvs_flag: true,
                    elemental_duration_in_tc_minus1: Some(0),
                    ..SubLayerHrd::default()
                },
                SubLayerHrd {
                    low_delay_hrd_flag: true,
                    ..SubLayerHrd::default()
                },
            ],
            ..HrdParameters::default()
        }
    );

    // HRD 3: bits 1681..1702, cprms_present_flag 0: HRD 2's common information
    let h3 = &vps.hrd[3].hrd_parameters;
    assert_eq!(
        h3,
        &HrdParameters {
            sub_layers: vec![
                SubLayerHrd {
                    fixed_pic_rate_within_cvs_flag: true,
                    elemental_duration_in_tc_minus1: Some(1),
                    cpb_cnt_minus1: 2,
                    ..SubLayerHrd::default()
                },
                SubLayerHrd {
                    cpb_cnt_minus1: 3,
                    ..SubLayerHrd::default()
                },
            ],
            ..HrdParameters::default()
        }
    );

    // bit 1703
    assert!(!vps.vps_extension_flag);

    // The rest of the stream parses as in the clip it was made from
    let base = parse_hevc(&clip("hevc_x265_hrd_vui_64x64.hevc")).unwrap();
    assert_eq!(stream.slices.len(), base.slices.len());
    assert_eq!(stream.sps_map.len(), base.sps_map.len());
    let base_vps = base.vps_map.get(&0).unwrap();
    assert!(base_vps.hrd.is_empty() && !base_vps.vps_extension_flag);
}

/// The parse needs every bit up to vps_extension_flag and the rbsp_stop_one_bit after it, and
/// no more: the prefix of `rbsp` that ends inside the byte holding the stop bit is the first to
/// parse (#1129: a prefix that cuts the stop bit off fails the rbsp_trailing_bits() check).
/// `flag_bit`: the position of vps_extension_flag in the RBSP (trace_headers position - 16).
fn check_prefixes(rbsp: &[u8], flag_bit: usize) {
    let needed = (flag_bit + 1) / 8 + 1;
    for len in 0..=rbsp.len() {
        let r = parse_vps(&rbsp[..len]);
        assert_eq!(r.is_ok(), len >= needed, "len {len}: {r:?}");
    }
}

#[test]
fn x265_vps_prefixes_end_at_vps_extension_flag() {
    check_prefixes(
        &first_vps_rbsp(&clip("hevc_x265_vps_hrd_64x64.hevc")),
        1703 - 16,
    );
    check_prefixes(
        &first_vps_rbsp(&clip("hevc_x265_hrd_vui_64x64.hevc")),
        264 - 16,
    );
}

// ---------------------------------------------------------------------------
// Streams built bit by bit
// ---------------------------------------------------------------------------

/// cprms_present_flag 0 after an HRD with NAL and VCL HRD and sub-picture parameters: the
/// common information is HRD 0's (7.4.3.1), so each sub-layer carries NAL and VCL
/// sub_layer_hrd_parameters( ) with the du fields; vps_extension_flag 1 follows them.
#[test]
fn cprms_present_flag_0_takes_the_common_information_before() {
    let common = HrdParameters {
        nal_hrd_parameters_present_flag: true,
        vcl_hrd_parameters_present_flag: true,
        sub_pic_hrd_params_present_flag: true,
        tick_divisor_minus2: 255,
        du_cpb_removal_delay_increment_length_minus1: 31,
        sub_pic_cpb_params_in_pic_timing_sei_flag: true,
        dpb_output_delay_du_length_minus1: 31,
        bit_rate_scale: 15,
        cpb_size_scale: 15,
        cpb_size_du_scale: 15,
        initial_cpb_removal_delay_length_minus1: 31,
        au_cpb_removal_delay_length_minus1: 0,
        dpb_output_delay_length_minus1: 31,
        sub_layers: Vec::new(),
    };
    let h0 = HrdParameters {
        sub_layers: (0..3).map(|i| sub_layer(i, true, true, true)).collect(),
        ..common.clone()
    };
    let h1 = HrdParameters {
        sub_layers: (0..3).map(|i| sub_layer(2 - i, true, true, true)).collect(),
        ..common
    };
    let hrd = vec![
        VpsHrd {
            hrd_layer_set_idx: 0,
            cprms_present_flag: true,
            hrd_parameters: h0,
        },
        VpsHrd {
            hrd_layer_set_idx: 2,
            cprms_present_flag: false,
            hrd_parameters: h1,
        },
    ];
    let mut s = Spec::new(2, 2, hrd.clone());
    s.extension_flag = true;
    let vps = parse_vps(&vps_rbsp(&s)).unwrap();
    assert_eq!(vps.hrd, hrd);
    assert!(vps.vps_extension_flag);
}

/// The first HRD never reads cprms_present_flag (inferred 1); without timing information there
/// is no HRD list and vps_extension_flag comes right after the layer sets.
#[test]
fn first_hrd_and_no_timing_info() {
    let h = HrdParameters {
        sub_layers: vec![sub_layer(0, false, false, false)],
        ..HrdParameters::default()
    };
    let one = vec![VpsHrd {
        hrd_layer_set_idx: 0,
        cprms_present_flag: true,
        hrd_parameters: h,
    }];
    let vps = parse_vps(&vps_rbsp(&Spec::new(0, 0, one.clone()))).unwrap();
    assert_eq!(vps.hrd, one);

    let mut s = Spec::new(0, 5, Vec::new());
    s.timing = None;
    s.max_layer_id = 62;
    s.extension_flag = true;
    let vps = parse_vps(&vps_rbsp(&s)).unwrap();
    assert!(vps.timing_info.is_none() && vps.hrd.is_empty());
    assert_eq!(
        (vps.vps_num_layer_sets_minus1, vps.vps_max_layer_id),
        (5, 62)
    );
    assert!(vps.vps_extension_flag);

    // Timing information with no HRD
    let mut s = Spec::new(0, 0, Vec::new());
    s.extension_flag = true;
    let vps = parse_vps(&vps_rbsp(&s)).unwrap();
    assert_eq!(vps.vps_num_hrd_parameters, 0);
    assert!(vps.timing_info.is_some() && vps.vps_extension_flag);
}

fn empty_hrd(idx: u16) -> VpsHrd {
    VpsHrd {
        hrd_layer_set_idx: idx,
        cprms_present_flag: true,
        hrd_parameters: HrdParameters {
            sub_layers: vec![sub_layer(0, false, false, false)],
            ..HrdParameters::default()
        },
    }
}

/// 7.4.3.1 ranges: one past the limit is rejected, the limit itself parses.
#[test]
fn ranges_are_checked() {
    // vps_num_layer_sets_minus1 0..=1023
    let mut s = Spec::new(0, 1023, Vec::new());
    assert_eq!(
        parse_vps(&vps_rbsp(&s)).unwrap().vps_num_layer_sets_minus1,
        1023
    );
    s.num_layer_sets_minus1 = 1024;
    rejects(parse_vps(&vps_rbsp(&s)), "vps_num_layer_sets_minus1");
    s.num_layer_sets_minus1 = u64::from(u32::MAX) - 1;
    rejects(parse_vps(&vps_rbsp(&s)), "vps_num_layer_sets_minus1");

    // vps_num_hrd_parameters 0..=vps_num_layer_sets_minus1 + 1
    let s = Spec::new(0, 1, vec![empty_hrd(0), empty_hrd(1)]);
    assert_eq!(parse_vps(&vps_rbsp(&s)).unwrap().hrd.len(), 2);
    let mut s = Spec::new(0, 1, vec![empty_hrd(0), empty_hrd(1)]);
    s.num_hrd_override = Some(3);
    rejects(parse_vps(&vps_rbsp(&s)), "vps_num_hrd_parameters");
    s.num_hrd_override = Some(u64::from(u32::MAX) - 1);
    rejects(parse_vps(&vps_rbsp(&s)), "vps_num_hrd_parameters");

    // hrd_layer_set_idx ( vps_base_layer_internal_flag ? 0 : 1 )..=vps_num_layer_sets_minus1
    let s = Spec::new(0, 1, vec![empty_hrd(2)]);
    rejects(parse_vps(&vps_rbsp(&s)), "hrd_layer_set_idx[0]");
    let s = Spec::new(0, 1, vec![empty_hrd(0), empty_hrd(2)]);
    rejects(parse_vps(&vps_rbsp(&s)), "hrd_layer_set_idx[1]");
    let mut s = Spec::new(0, 1, vec![empty_hrd(0)]);
    s.base_layer_internal = false;
    rejects(parse_vps(&vps_rbsp(&s)), "hrd_layer_set_idx[0]");
    let mut s = Spec::new(0, 1, vec![empty_hrd(1)]);
    s.base_layer_internal = false;
    assert_eq!(
        parse_vps(&vps_rbsp(&s)).unwrap().hrd[0].hrd_layer_set_idx,
        1
    );

    // An error inside hrd_parameters( ) is passed on
    let mut bad = empty_hrd(0);
    bad.hrd_parameters.sub_layers[0].cpb_cnt_minus1 = 32;
    rejects(
        parse_vps(&vps_rbsp(&Spec::new(0, 0, vec![bad]))),
        "cpb_cnt_minus1",
    );
}

// ---------------------------------------------------------------------------
// Round trip
// ---------------------------------------------------------------------------

/// The common information of `h` replaced by `prev`'s, the sub-layer HRDs rebuilt to match it.
fn inherit(prev: &HrdParameters, h: &HrdParameters) -> HrdParameters {
    let sub_layers = h
        .sub_layers
        .iter()
        .map(|s| {
            let n = sub_layer(
                s.cpb_cnt_minus1,
                prev.nal_hrd_parameters_present_flag,
                prev.vcl_hrd_parameters_present_flag,
                prev.sub_pic_hrd_params_present_flag,
            );
            SubLayerHrd {
                nal: n.nal,
                vcl: n.vcl,
                ..s.clone()
            }
        })
        .collect();
    HrdParameters {
        sub_layers,
        ..prev.clone()
    }
}

fn cpb_strategy(sub_pic: bool) -> impl Strategy<Value = CpbSpec> {
    (
        any::<u32>().prop_map(|v| v.min(u32::MAX - 1)),
        any::<u32>().prop_map(|v| v.min(u32::MAX - 1)),
        0u32..100_000,
        0u32..100_000,
        any::<bool>(),
    )
        .prop_map(move |(br, cs, du, bdu, cbr)| CpbSpec {
            bit_rate_value_minus1: br,
            cpb_size_value_minus1: cs,
            cpb_size_du_value_minus1: sub_pic.then_some(du),
            bit_rate_du_value_minus1: sub_pic.then_some(bdu),
            cbr_flag: cbr,
        })
}

fn sub_layer_strategy(nal: bool, vcl: bool, sub_pic: bool) -> impl Strategy<Value = SubLayerHrd> {
    (
        any::<bool>(),
        any::<bool>(),
        0u32..=2047,
        any::<bool>(),
        0u32..=3,
    )
        .prop_flat_map(move |(general, within, dur, low_delay, cnt)| {
            let within = general || within;
            let low_delay = !within && low_delay;
            let cnt = if low_delay { 0 } else { cnt };
            let n = cnt as usize + 1;
            (
                prop::collection::vec(cpb_strategy(sub_pic), if nal { n } else { 0 }),
                prop::collection::vec(cpb_strategy(sub_pic), if vcl { n } else { 0 }),
            )
                .prop_map(move |(nal, vcl)| SubLayerHrd {
                    fixed_pic_rate_general_flag: general,
                    fixed_pic_rate_within_cvs_flag: within,
                    elemental_duration_in_tc_minus1: within.then_some(dur),
                    low_delay_hrd_flag: low_delay,
                    cpb_cnt_minus1: cnt,
                    nal,
                    vcl,
                })
        })
}

fn hrd_strategy(max_sub_layers_minus1: u8) -> impl Strategy<Value = HrdParameters> {
    (
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        (any::<u8>(), 0u8..32, any::<bool>(), 0u8..32),
        (0u8..16, 0u8..16, 0u8..16),
        (0u8..32, 0u8..32, 0u8..32),
    )
        .prop_flat_map(move |(nal, vcl, sub_pic, du, scales, lengths)| {
            let common = nal || vcl;
            let sub_pic = common && sub_pic;
            prop::collection::vec(
                sub_layer_strategy(nal, vcl, sub_pic),
                max_sub_layers_minus1 as usize + 1,
            )
            .prop_map(move |sub_layers| {
                let mut h = HrdParameters {
                    nal_hrd_parameters_present_flag: nal,
                    vcl_hrd_parameters_present_flag: vcl,
                    sub_pic_hrd_params_present_flag: sub_pic,
                    sub_layers,
                    ..HrdParameters::default()
                };
                if sub_pic {
                    h.tick_divisor_minus2 = du.0;
                    h.du_cpb_removal_delay_increment_length_minus1 = du.1;
                    h.sub_pic_cpb_params_in_pic_timing_sei_flag = du.2;
                    h.dpb_output_delay_du_length_minus1 = du.3;
                    h.cpb_size_du_scale = scales.2;
                }
                if common {
                    h.bit_rate_scale = scales.0;
                    h.cpb_size_scale = scales.1;
                    h.initial_cpb_removal_delay_length_minus1 = lengths.0;
                    h.au_cpb_removal_delay_length_minus1 = lengths.1;
                    h.dpb_output_delay_length_minus1 = lengths.2;
                }
                h
            })
        })
}

fn spec_strategy() -> impl Strategy<Value = Spec> {
    (0u8..=6, 0u8..=62, 0u64..=8, any::<bool>(), any::<bool>()).prop_flat_map(
        |(subs, max_layer_id, sets, base, ext)| {
            let min_idx = u16::from(!base);
            let max_hrd = (sets + 1 - u64::from(min_idx)) as usize;
            (
                prop::collection::vec((hrd_strategy(subs), any::<bool>()), 0..=max_hrd.min(4)),
                any::<bool>(),
            )
                .prop_map(move |(list, timing)| {
                    let mut hrd: Vec<VpsHrd> = Vec::new();
                    for (i, (h, cprms)) in list.into_iter().enumerate() {
                        let cprms = i == 0 || cprms;
                        let h = match hrd.last() {
                            Some(prev) if !cprms => inherit(&prev.hrd_parameters, &h),
                            _ => h,
                        };
                        hrd.push(VpsHrd {
                            hrd_layer_set_idx: min_idx + i as u16,
                            cprms_present_flag: cprms,
                            hrd_parameters: h,
                        });
                    }
                    Spec {
                        base_layer_internal: base,
                        max_sub_layers_minus1: subs,
                        max_layer_id,
                        num_layer_sets_minus1: sets,
                        timing: timing.then_some(hrd),
                        num_hrd_override: None,
                        extension_flag: ext,
                    }
                })
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Every written field comes back, and vps_extension_flag after the HRDs is read from its
    /// own bit; every shorter prefix of the RBSP than the byte holding it fails.
    #[test]
    fn vps_hrd_round_trips(s in spec_strategy()) {
        let rbsp = vps_rbsp(&s);
        let vps = parse_vps(&rbsp).unwrap();
        prop_assert_eq!(vps.vps_max_sub_layers_minus1, s.max_sub_layers_minus1);
        prop_assert_eq!(vps.vps_max_layer_id, s.max_layer_id);
        prop_assert_eq!(u64::from(vps.vps_num_layer_sets_minus1), s.num_layer_sets_minus1);
        prop_assert_eq!(vps.timing_info.is_some(), s.timing.is_some());
        let want = s.timing.clone().unwrap_or_default();
        prop_assert_eq!(usize::from(vps.vps_num_hrd_parameters), want.len());
        prop_assert_eq!(&vps.hrd, &want);
        prop_assert_eq!(vps.vps_extension_flag, s.extension_flag);
        // The stop bit is the last 1 of the RBSP; vps_extension_flag is the bit before it
        let last = rbsp.len() - 1;
        let stop = last * 8 + 7 - rbsp[last].trailing_zeros() as usize;
        prop_assert!(parse_vps(&rbsp[..(stop - 1) / 8]).is_err());
    }
}

/// profile_tier_level( 1, 2 ) with sub-layer 0 carrying profile and level, sub-layer 1 level
/// only (7.3.3): the general part, the sub-layer present flags, reserved_zero_2bits up to 8
/// sub-layers, then 88 profile bits and 8 level bits per present sub-layer.
fn ptl_with_sub_layers(w: &mut BitWriter) {
    w.u(2, 0)
        .flag(true)
        .u(5, 2)
        .u(32, 0x2000_0000)
        .u(4, 0b1011)
        .u(44, 0); // Main 10, High
    w.u(8, 150);
    w.flag(true).flag(true).flag(false).flag(true); // sub-layer 0: both; 1: level only
    for _ in 2..8 {
        w.u(2, 0);
    }
    w.u(2, 1)
        .flag(true)
        .u(5, 1)
        .u(32, 0xFFFF_FFFF)
        .u(48, 0x0000_FFFF_0000); // 88 bits
    w.u(8, 90).u(8, 63);
}

/// The VPS reads the sub-layer profile and level fields; the SPS skips the same 88 + 8 bits and
/// its fields after profile_tier_level( ) line up.
#[test]
fn sub_layer_profile_and_level_are_read_in_the_vps_and_skipped_in_the_sps() {
    let mut w = BitWriter::default();
    w.u(4, 3)
        .flag(true)
        .flag(true)
        .u(6, 0)
        .u(3, 2)
        .flag(true)
        .u(16, 0xFFFF);
    ptl_with_sub_layers(&mut w);
    w.flag(false).ue(4).ue(2).ue(0); // ordering info for the highest sub-layer only
    w.u(6, 0).ue(0).flag(false).flag(false); // max layer id, layer sets, no timing, no ext
    let vps = parse_vps(&w.finish()).unwrap();
    let ptl = &vps.profile_tier_level;
    assert_eq!(
        (
            ptl.general_profile_idc,
            ptl.general_tier_flag,
            ptl.general_level_idc
        ),
        (2, true, 150)
    );
    let subs: Vec<_> = ptl
        .sub_layer_profile_tier_level
        .iter()
        .map(|s| {
            (
                s.sub_layer_profile_present_flag,
                s.sub_layer_level_present_flag,
                s.sub_layer_profile_space,
                s.sub_layer_tier_flag,
                s.sub_layer_profile_idc,
                s.sub_layer_level_idc,
            )
        })
        .collect();
    assert_eq!(
        subs,
        [(true, true, 1, true, 1, 90), (false, true, 0, false, 0, 63)]
    );
    assert_eq!(vps.vps_max_dec_pic_buffering_minus1, [4]);

    let mut w = BitWriter::default();
    w.u(4, 3).u(3, 2).flag(true);
    ptl_with_sub_layers(&mut w);
    w.ue(5).ue(1).ue(64).ue(48).flag(false); // sps id, 4:2:0, size, no conformance window
    w.ue(0).ue(0).ue(4).flag(false).ue(4).ue(0).ue(0); // depths, poc lsb, ordering (highest)
    w.ue(0).ue(3).ue(0).ue(3).ue(0).ue(0); // block sizes: CTB 64, TB 4..32, hierarchy depths
    w.flag(false).flag(false).flag(false).flag(false); // scaling list, amp, sao, pcm
    w.ue(0).flag(false).flag(false).flag(false); // no RPS, no long-term, tmvp, smoothing
    w.flag(false).flag(false); // vui, extension
    let sps = bitvue_hevc::parse_sps(&w.finish()).unwrap();
    assert_eq!(sps.profile_tier_level.general_level_idc, 150);
    assert!(sps.profile_tier_level.general_tier_flag);
    assert_eq!(sps.profile_tier_level.general_profile_idc.idc(), 2);
    assert_eq!(sps.sps_seq_parameter_set_id, 5);
    assert_eq!(
        (
            sps.pic_width_in_luma_samples,
            sps.pic_height_in_luma_samples
        ),
        (64, 48)
    );
    assert_eq!(sps.sps_max_dec_pic_buffering_minus1[2], 4);
}

bitvue_test_alloc::install!();
