//! vui_parameters() to the end (E.2.1), hrd_parameters() (E.2.2, E.2.3) and sps_extension()
//! (7.3.2.2.1-7.3.2.2.3, F.7.3.2.2.4, I.7.3.2.2.5) on SPSs built bit by bit (#924).
//!
//! - Round trip: random VUI / HRD / extension contents are written, parsed, and must come back
//!   field for field, with the extension after the VUI as the alignment check.
//! - Every branch of the syntax (sub-picture HRD, VCL HRD, low-delay without cpb_cnt_minus1,
//!   the 3D extension FFmpeg does not read, a monochrome / 10-bit palette predictor).
//! - Range checks and truncation at every byte.
//!
//! The FFmpeg oracle for real clips is in `x265_clip_oracle_test.rs`.

use bitvue_hevc::{
    parse_sps, BitstreamRestriction, CpbSpec, HevcError, HrdParameters, Sps, Sps3dExtension,
    SpsRangeExtension, SpsSccExtension, SubLayerHrd,
};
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

// ---------------------------------------------------------------------------
// Model of the SPS tail
// ---------------------------------------------------------------------------

/// video_format, video_full_range_flag, (colour_primaries, transfer, matrix).
type Signal = (u8, bool, Option<(u8, u8, u8)>);

#[derive(Debug, Clone, Default)]
struct Vui {
    aspect: Option<(u8, (u16, u16))>,
    overscan: Option<bool>,
    signal: Option<Signal>,
    chroma_loc: Option<(u32, u32)>,
    neutral_field_ffi: (bool, bool, bool),
    display_window: Option<[u32; 4]>,
    /// (num_units_in_tick, time_scale, num_ticks_poc_diff_one_minus1, hrd_parameters)
    timing: Option<(u32, u32, Option<u32>, Option<HrdParameters>)>,
    restriction: Option<BitstreamRestriction>,
}

#[derive(Debug, Clone, Default)]
struct Ext {
    range: Option<SpsRangeExtension>,
    multilayer: Option<bool>,
    three_d: Option<Sps3dExtension>,
    scc: Option<SpsSccExtension>,
    /// sps_extension_4bits and the sps_extension_data_flag bits after the extensions.
    four_bits: u8,
    data: Vec<bool>,
}

#[derive(Debug, Clone)]
struct Spec {
    max_sub_layers_minus1: u8,
    chroma_format_idc: u64,
    bit_depth_luma: u8,
    bit_depth_chroma: u8,
    vui: Option<Vui>,
    /// None: sps_extension_present_flag 0.
    ext: Option<Ext>,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            max_sub_layers_minus1: 0,
            chroma_format_idc: 1,
            bit_depth_luma: 8,
            bit_depth_chroma: 8,
            vui: Some(Vui::default()),
            ext: None,
        }
    }
}

fn write_hrd(w: &mut BitWriter, h: &HrdParameters) {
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

fn write_vui(w: &mut BitWriter, v: &Vui, max_sub_layers_minus1: u8) {
    w.flag(v.aspect.is_some());
    if let Some((idc, (sw, sh))) = v.aspect {
        w.u(8, idc.into());
        if idc == 255 {
            w.u(16, sw.into()).u(16, sh.into());
        }
    }
    w.flag(v.overscan.is_some());
    if let Some(o) = v.overscan {
        w.flag(o);
    }
    w.flag(v.signal.is_some());
    if let Some((fmt, full, colour)) = v.signal {
        w.u(3, fmt.into()).flag(full).flag(colour.is_some());
        if let Some((p, t, m)) = colour {
            w.u(8, p.into()).u(8, t.into()).u(8, m.into());
        }
    }
    w.flag(v.chroma_loc.is_some());
    if let Some((t, b)) = v.chroma_loc {
        w.ue(t.into()).ue(b.into());
    }
    let (n, f, ffi) = v.neutral_field_ffi;
    w.flag(n).flag(f).flag(ffi);
    w.flag(v.display_window.is_some());
    if let Some(d) = v.display_window {
        for x in d {
            w.ue(x.into());
        }
    }
    w.flag(v.timing.is_some());
    if let Some((tick, scale, poc, hrd)) = &v.timing {
        w.u(32, (*tick).into()).u(32, (*scale).into());
        w.flag(poc.is_some());
        if let Some(p) = poc {
            w.ue((*p).into());
        }
        w.flag(hrd.is_some());
        if let Some(h) = hrd {
            assert_eq!(h.sub_layers.len(), max_sub_layers_minus1 as usize + 1);
            write_hrd(w, h);
        }
    }
    w.flag(v.restriction.is_some());
    if let Some(r) = v.restriction {
        w.flag(r.tiles_fixed_structure_flag)
            .flag(r.motion_vectors_over_pic_boundaries_flag)
            .flag(r.restricted_ref_pic_lists_flag)
            .ue(r.min_spatial_segmentation_idc.into())
            .ue(r.max_bytes_per_pic_denom.into())
            .ue(r.max_bits_per_min_cu_denom.into())
            .ue(r.log2_max_mv_length_horizontal.into())
            .ue(r.log2_max_mv_length_vertical.into());
    }
}

fn write_ext(w: &mut BitWriter, e: &Ext, spec: &Spec) {
    w.flag(e.range.is_some())
        .flag(e.multilayer.is_some())
        .flag(e.three_d.is_some())
        .flag(e.scc.is_some())
        .u(4, e.four_bits.into());
    if let Some(r) = e.range {
        for b in [
            r.transform_skip_rotation_enabled_flag,
            r.transform_skip_context_enabled_flag,
            r.implicit_rdpcm_enabled_flag,
            r.explicit_rdpcm_enabled_flag,
            r.extended_precision_processing_flag,
            r.intra_smoothing_disabled_flag,
            r.high_precision_offsets_enabled_flag,
            r.persistent_rice_adaptation_enabled_flag,
            r.cabac_bypass_alignment_enabled_flag,
        ] {
            w.flag(b);
        }
    }
    if let Some(m) = e.multilayer {
        w.flag(m);
    }
    if let Some(d) = e.three_d {
        w.flag(d.iv_di_mc_enabled_flag[0])
            .flag(d.iv_mv_scal_enabled_flag[0])
            .ue(d.log2_ivmc_sub_pb_size_minus3.into())
            .flag(d.iv_res_pred_enabled_flag)
            .flag(d.depth_ref_enabled_flag)
            .flag(d.vsp_mc_enabled_flag)
            .flag(d.dbbp_enabled_flag);
        w.flag(d.iv_di_mc_enabled_flag[1])
            .flag(d.iv_mv_scal_enabled_flag[1])
            .flag(d.tex_mc_enabled_flag)
            .ue(d.log2_texmc_sub_pb_size_minus3.into())
            .flag(d.intra_contour_enabled_flag)
            .flag(d.intra_dc_only_wedge_enabled_flag)
            .flag(d.cqt_cu_part_pred_enabled_flag)
            .flag(d.inter_dc_only_enabled_flag)
            .flag(d.skip_intra_enabled_flag);
    }
    if let Some(s) = &e.scc {
        w.flag(s.sps_curr_pic_ref_enabled_flag)
            .flag(s.palette_mode_enabled_flag);
        if s.palette_mode_enabled_flag {
            w.ue(s.palette_max_size.into())
                .ue(s.delta_palette_max_predictor_size.into())
                .flag(s.sps_palette_predictor_initializers_present_flag);
            if s.sps_palette_predictor_initializers_present_flag {
                w.ue(s.sps_palette_predictor_initializers[0].len() as u64 - 1);
                for (comp, values) in s.sps_palette_predictor_initializers.iter().enumerate() {
                    let bits = if comp == 0 {
                        spec.bit_depth_luma
                    } else {
                        spec.bit_depth_chroma
                    };
                    for &v in values {
                        w.u(bits.into(), v.into());
                    }
                }
            }
        }
        w.u(2, s.motion_vector_resolution_control_idc.into())
            .flag(s.intra_boundary_filtering_disabled_flag);
    }
    for &b in &e.data {
        w.flag(b);
    }
}

/// The SPS RBSP and the number of syntax bits in it (before rbsp_trailing_bits()).
fn sps_rbsp(spec: &Spec) -> (Vec<u8>, usize) {
    let n = spec.max_sub_layers_minus1;
    let mut w = BitWriter::default();
    w.u(4, 0).u(3, n.into()).flag(n == 0);
    // profile_tier_level(1, n): no sub-layer profile / level
    w.u(2, 0)
        .flag(false)
        .u(5, 1)
        .u(32, 0x6000_0000)
        .u(4, 0b1001);
    w.u(44, 0).u(8, 93);
    w.u(2 * u32::from(n), 0);
    if n > 0 {
        w.u(2 * (8 - u32::from(n)), 0);
    }
    w.ue(0).ue(spec.chroma_format_idc);
    if spec.chroma_format_idc == 3 {
        w.flag(false);
    }
    w.ue(64).ue(64).flag(false);
    w.ue((spec.bit_depth_luma - 8).into())
        .ue((spec.bit_depth_chroma - 8).into());
    w.ue(4); // log2_max_pic_order_cnt_lsb_minus4
    w.flag(true);
    for _ in 0..=n {
        w.ue(0).ue(0).ue(0);
    }
    w.ue(0).ue(3).ue(0).ue(3); // MinCb 8, CTB 64, MinTb 4, MaxTb 32
    w.ue(0).ue(0);
    w.flag(false).flag(false).flag(false).flag(false); // scaling list, amp, sao, pcm
    w.ue(0).flag(false); // no st RPS, no long-term
    w.flag(true).flag(true); // temporal mvp, strong intra smoothing
    w.flag(spec.vui.is_some());
    if let Some(v) = &spec.vui {
        write_vui(&mut w, v, n);
    }
    w.flag(spec.ext.is_some());
    if let Some(e) = &spec.ext {
        write_ext(&mut w, e, spec);
    }
    let syntax_bits = w.bits.len();
    (w.finish(), syntax_bits)
}

fn parse(spec: &Spec) -> Result<Sps, HevcError> {
    parse_sps(&sps_rbsp(spec).0)
}

/// Parsed SPS against the model, field by field.
fn check(spec: &Spec, sps: &Sps) {
    let ext = &sps.sps_extension;
    match &spec.ext {
        None => {
            assert!(!ext.sps_extension_present_flag);
            assert!(ext.range.is_none() && ext.scc.is_none() && ext.three_d.is_none());
        }
        Some(e) => {
            assert!(ext.sps_extension_present_flag);
            assert_eq!(ext.sps_range_extension_flag, e.range.is_some());
            assert_eq!(ext.sps_multilayer_extension_flag, e.multilayer.is_some());
            assert_eq!(ext.sps_3d_extension_flag, e.three_d.is_some());
            assert_eq!(ext.sps_scc_extension_flag, e.scc.is_some());
            assert_eq!(ext.sps_extension_4bits, e.four_bits);
            assert_eq!(ext.range, e.range);
            assert_eq!(ext.inter_view_mv_vert_constraint_flag, e.multilayer);
            assert_eq!(ext.three_d, e.three_d);
            assert_eq!(ext.scc, e.scc);
        }
    }
    assert_eq!(sps.vui_parameters_present_flag, spec.vui.is_some());
    let Some(m) = &spec.vui else {
        assert!(sps.vui_parameters.is_none());
        return;
    };
    let v = sps.vui_parameters.as_ref().unwrap();
    assert_eq!(v.aspect_ratio_info_present_flag, m.aspect.is_some());
    assert_eq!(v.aspect_ratio_idc, m.aspect.map(|a| a.0));
    let sar = m.aspect.filter(|a| a.0 == 255).map(|a| a.1);
    assert_eq!(v.sar_width, sar.map(|s| s.0));
    assert_eq!(v.sar_height, sar.map(|s| s.1));
    assert_eq!(v.overscan_appropriate_flag, m.overscan);
    assert_eq!(v.video_format, m.signal.map(|s| s.0));
    assert_eq!(v.video_full_range_flag, m.signal.map(|s| s.1));
    let colour = m.signal.and_then(|s| s.2);
    assert_eq!(
        v.colour_description_present_flag,
        m.signal.map(|s| s.2.is_some())
    );
    assert_eq!(v.colour_primaries, colour.map(|c| c.0));
    assert_eq!(v.transfer_characteristics, colour.map(|c| c.1));
    assert_eq!(v.matrix_coeffs, colour.map(|c| c.2));
    assert_eq!(v.chroma_loc_info_present_flag, m.chroma_loc.is_some());
    assert_eq!(
        v.chroma_sample_loc_type_top_field,
        m.chroma_loc.map(|c| c.0)
    );
    assert_eq!(
        v.chroma_sample_loc_type_bottom_field,
        m.chroma_loc.map(|c| c.1)
    );
    assert_eq!(
        (
            v.neutral_chroma_indication_flag,
            v.field_seq_flag,
            v.frame_field_info_present_flag
        ),
        m.neutral_field_ffi
    );
    assert_eq!(v.default_display_window_flag, m.display_window.is_some());
    assert_eq!(
        [
            v.def_disp_win_left_offset,
            v.def_disp_win_right_offset,
            v.def_disp_win_top_offset,
            v.def_disp_win_bottom_offset
        ],
        m.display_window.unwrap_or_default()
    );
    assert_eq!(v.timing_info_present_flag, m.timing.is_some());
    assert_eq!(v.num_units_in_tick, m.timing.as_ref().map(|t| t.0));
    assert_eq!(v.time_scale, m.timing.as_ref().map(|t| t.1));
    let poc = m.timing.as_ref().and_then(|t| t.2);
    assert_eq!(v.poc_proportional_to_timing_flag, poc.is_some());
    assert_eq!(v.num_ticks_poc_diff_one_minus1, poc);
    let hrd = m.timing.as_ref().and_then(|t| t.3.as_ref());
    assert_eq!(v.hrd_parameters_present_flag, hrd.is_some());
    assert_eq!(v.hrd_parameters.as_ref(), hrd);
    assert_eq!(v.bitstream_restriction_flag, m.restriction.is_some());
    assert_eq!(v.bitstream_restriction, m.restriction);
}

// ---------------------------------------------------------------------------
// Strategies (only spec-consistent combinations: inferred values as E.3.2 infers them)
// ---------------------------------------------------------------------------

fn cpb_spec(sub_pic: bool) -> impl Strategy<Value = CpbSpec> {
    (
        any::<u32>().prop_map(|v| v.min(u32::MAX - 1)),
        any::<u32>().prop_map(|v| v.min(u32::MAX - 1)),
        0u32..100_000,
        0u32..100_000,
        any::<bool>(),
    )
        .prop_map(move |(br, cs, cs_du, br_du, cbr)| CpbSpec {
            bit_rate_value_minus1: br,
            cpb_size_value_minus1: cs,
            cpb_size_du_value_minus1: sub_pic.then_some(cs_du),
            bit_rate_du_value_minus1: sub_pic.then_some(br_du),
            cbr_flag: cbr,
        })
}

fn sub_layer(nal: bool, vcl: bool, sub_pic: bool) -> impl Strategy<Value = SubLayerHrd> {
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
                prop::collection::vec(cpb_spec(sub_pic), if nal { n } else { 0 }),
                prop::collection::vec(cpb_spec(sub_pic), if vcl { n } else { 0 }),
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

fn hrd(max_sub_layers_minus1: u8) -> impl Strategy<Value = HrdParameters> {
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
                sub_layer(nal, vcl, sub_pic),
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

fn restriction() -> impl Strategy<Value = BitstreamRestriction> {
    (
        any::<(bool, bool, bool)>(),
        0u32..=4095,
        0u32..=16,
        0u32..=16,
        0u32..=15,
        0u32..=15,
    )
        .prop_map(|((t, m, r), s, b, c, h, v)| BitstreamRestriction {
            tiles_fixed_structure_flag: t,
            motion_vectors_over_pic_boundaries_flag: m,
            restricted_ref_pic_lists_flag: r,
            min_spatial_segmentation_idc: s,
            max_bytes_per_pic_denom: b,
            max_bits_per_min_cu_denom: c,
            log2_max_mv_length_horizontal: h,
            log2_max_mv_length_vertical: v,
        })
}

fn vui(max_sub_layers_minus1: u8) -> impl Strategy<Value = Vui> {
    (
        prop::option::of((any::<u8>(), any::<(u16, u16)>())),
        prop::option::of(any::<bool>()),
        prop::option::of((
            0u8..8,
            any::<bool>(),
            prop::option::of(any::<(u8, u8, u8)>()),
        )),
        prop::option::of((0u32..=5, 0u32..=5)),
        any::<(bool, bool, bool)>(),
        prop::option::of(prop::array::uniform4(0u32..5000)),
        prop::option::of((
            any::<u32>(),
            any::<u32>(),
            prop::option::of(0u32..1_000_000),
            prop::option::of(hrd(max_sub_layers_minus1)),
        )),
        prop::option::of(restriction()),
    )
        .prop_map(
            |(aspect, overscan, signal, chroma_loc, nff, display_window, timing, restriction)| {
                Vui {
                    aspect,
                    overscan,
                    signal,
                    chroma_loc,
                    neutral_field_ffi: nff,
                    display_window,
                    timing,
                    restriction,
                }
            },
        )
}

fn range_ext() -> impl Strategy<Value = SpsRangeExtension> {
    prop::array::uniform9(any::<bool>()).prop_map(|b| SpsRangeExtension {
        transform_skip_rotation_enabled_flag: b[0],
        transform_skip_context_enabled_flag: b[1],
        implicit_rdpcm_enabled_flag: b[2],
        explicit_rdpcm_enabled_flag: b[3],
        extended_precision_processing_flag: b[4],
        intra_smoothing_disabled_flag: b[5],
        high_precision_offsets_enabled_flag: b[6],
        persistent_rice_adaptation_enabled_flag: b[7],
        cabac_bypass_alignment_enabled_flag: b[8],
    })
}

fn three_d_ext() -> impl Strategy<Value = Sps3dExtension> {
    (prop::array::uniform14(any::<bool>()), 0u32..4, 0u32..4).prop_map(|(b, a, t)| Sps3dExtension {
        iv_di_mc_enabled_flag: [b[0], b[1]],
        iv_mv_scal_enabled_flag: [b[2], b[3]],
        log2_ivmc_sub_pb_size_minus3: a,
        iv_res_pred_enabled_flag: b[4],
        depth_ref_enabled_flag: b[5],
        vsp_mc_enabled_flag: b[6],
        dbbp_enabled_flag: b[7],
        tex_mc_enabled_flag: b[8],
        log2_texmc_sub_pb_size_minus3: t,
        intra_contour_enabled_flag: b[9],
        intra_dc_only_wedge_enabled_flag: b[10],
        cqt_cu_part_pred_enabled_flag: b[11],
        inter_dc_only_enabled_flag: b[12],
        skip_intra_enabled_flag: b[13],
    })
}

/// SCC extension for `comps` components of `luma_bits` / `chroma_bits`.
fn scc_ext(comps: usize, luma_bits: u8, chroma_bits: u8) -> impl Strategy<Value = SpsSccExtension> {
    (
        any::<(bool, bool, bool, bool)>(),
        0u32..=64,
        0u32..=64,
        0u8..4,
        any::<u64>(),
        0usize..8,
    )
        .prop_map(
            move |((curr, palette, init, ibf), max, delta, mvr, seed, count)| {
                let mut e = SpsSccExtension {
                    sps_curr_pic_ref_enabled_flag: curr,
                    palette_mode_enabled_flag: palette,
                    motion_vector_resolution_control_idc: mvr,
                    intra_boundary_filtering_disabled_flag: ibf,
                    ..SpsSccExtension::default()
                };
                if palette {
                    e.palette_max_size = max;
                    e.delta_palette_max_predictor_size = delta;
                    let size = (max + delta) as usize;
                    e.sps_palette_predictor_initializers_present_flag = init && size > 0;
                    if e.sps_palette_predictor_initializers_present_flag {
                        let n = 1 + count % size;
                        let mut x = seed | 1;
                        for comp in 0..comps {
                            let bits = if comp == 0 { luma_bits } else { chroma_bits };
                            let values = (0..n)
                                .map(|_| {
                                    x ^= x << 13;
                                    x ^= x >> 7;
                                    x ^= x << 17;
                                    (x as u32) & ((1u32 << bits) - 1)
                                })
                                .collect();
                            e.sps_palette_predictor_initializers.push(values);
                        }
                    }
                }
                e
            },
        )
}

fn spec() -> impl Strategy<Value = Spec> {
    (
        0u8..=3,
        prop_oneof![Just(0u64), Just(1), Just(3)],
        8u8..=12,
        8u8..=12,
    )
        .prop_flat_map(|(n, cf, bl, bc)| {
            let comps = if cf == 0 { 1 } else { 3 };
            (
                prop::option::of(vui(n)),
                prop::option::of((
                    prop::option::of(range_ext()),
                    prop::option::of(any::<bool>()),
                    prop::option::of(three_d_ext()),
                    prop::option::of(scc_ext(comps, bl, bc)),
                    // sps_extension_4bits 0 must have no extension data after it
                    (0u8..16, prop::collection::vec(any::<bool>(), 0..20)),
                )),
            )
                .prop_map(move |(vui, ext)| Spec {
                    max_sub_layers_minus1: n,
                    chroma_format_idc: cf,
                    bit_depth_luma: bl,
                    bit_depth_chroma: bc,
                    vui,
                    ext: ext.map(|(range, multilayer, three_d, scc, (four_bits, data))| Ext {
                        range,
                        multilayer,
                        three_d,
                        scc,
                        four_bits,
                        data: if four_bits == 0 { Vec::new() } else { data },
                    }),
                })
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Whatever the VUI holds, every field comes back, and the SPS extensions after it line up.
    #[test]
    fn every_vui_hrd_and_extension_field_round_trips(spec in spec()) {
        let sps = parse(&spec).unwrap_or_else(|e| panic!("{e}\n{spec:#?}"));
        check(&spec, &sps);
    }

    /// Cut anywhere before the byte holding the last syntax bit: an error, never a panic or a
    /// value made up from the missing bits.
    #[test]
    fn truncated_sps_is_an_error(spec in spec(), cut in any::<prop::sample::Index>()) {
        let (rbsp, syntax_bits) = sps_rbsp(&spec);
        let last_byte = (syntax_bits - 1) / 8;
        // without extension data: data flags at the end are not read, so cut only before
        // the last bit the parser needs
        let needed = if spec.ext.as_ref().is_some_and(|e| !e.data.is_empty()) {
            (syntax_bits - 1 - spec.ext.as_ref().unwrap().data.len()) / 8
        } else {
            last_byte
        };
        let len = cut.index(needed + 1);
        prop_assert!(parse_sps(&rbsp[..len]).is_err(), "cut at {} of {}", len, rbsp.len());
    }
}

// ---------------------------------------------------------------------------
// Branches named one by one
// ---------------------------------------------------------------------------

fn spec_with_hrd(h: HrdParameters, n: u8) -> Spec {
    Spec {
        max_sub_layers_minus1: n,
        vui: Some(Vui {
            timing: Some((1001, 60000, None, Some(h))),
            ..Vui::default()
        }),
        ext: Some(Ext {
            multilayer: Some(true),
            ..Ext::default()
        }),
        ..Spec::default()
    }
}

/// sub_pic_hrd_params_present_flag 1 with both the NAL and the VCL HRD: the DU fields and the
/// du values in every CPB entry.
#[test]
fn sub_picture_hrd_with_nal_and_vcl_round_trips() {
    let spec_entry = |i: u32| CpbSpec {
        bit_rate_value_minus1: 1000 + i,
        cpb_size_value_minus1: 2000 + i,
        cpb_size_du_value_minus1: Some(30 + i),
        bit_rate_du_value_minus1: Some(40 + i),
        cbr_flag: i % 2 == 1,
    };
    let h = HrdParameters {
        nal_hrd_parameters_present_flag: true,
        vcl_hrd_parameters_present_flag: true,
        sub_pic_hrd_params_present_flag: true,
        tick_divisor_minus2: 255,
        du_cpb_removal_delay_increment_length_minus1: 31,
        sub_pic_cpb_params_in_pic_timing_sei_flag: true,
        dpb_output_delay_du_length_minus1: 17,
        bit_rate_scale: 15,
        cpb_size_scale: 3,
        cpb_size_du_scale: 9,
        initial_cpb_removal_delay_length_minus1: 0,
        au_cpb_removal_delay_length_minus1: 31,
        dpb_output_delay_length_minus1: 4,
        sub_layers: vec![SubLayerHrd {
            fixed_pic_rate_general_flag: true,
            fixed_pic_rate_within_cvs_flag: true,
            elemental_duration_in_tc_minus1: Some(2047),
            low_delay_hrd_flag: false,
            cpb_cnt_minus1: 31,
            nal: (0..32).map(spec_entry).collect(),
            vcl: (100..132).map(spec_entry).collect(),
        }],
    };
    let spec = spec_with_hrd(h, 0);
    check(&spec, &parse(&spec).unwrap());
}

/// fixed_pic_rate_general_flag 0, fixed_pic_rate_within_cvs_flag 0, low_delay_hrd_flag 1: no
/// elemental duration and no cpb_cnt_minus1 (inferred 0, one CPB entry). Neither HRD present:
/// no common fields after the two flags, the lengths keep their inferred 23.
#[test]
fn low_delay_sub_layer_has_no_cpb_cnt_and_no_hrd_has_inferred_lengths() {
    let low_delay = SubLayerHrd {
        low_delay_hrd_flag: true,
        ..SubLayerHrd::default()
    };
    let not_low_delay = SubLayerHrd {
        cpb_cnt_minus1: 5,
        ..SubLayerHrd::default()
    };
    let h = HrdParameters {
        sub_layers: vec![low_delay, not_low_delay.clone(), not_low_delay],
        ..HrdParameters::default()
    };
    assert_eq!(h.au_cpb_removal_delay_length_minus1, 23);
    let spec = spec_with_hrd(h, 2);
    check(&spec, &parse(&spec).unwrap());
}

/// The 3D extension (which FFmpeg 9.1 does not read) between the multilayer and SCC extensions,
/// SCC on a monochrome 10-bit SPS: one component of 10-bit palette predictor entries.
#[test]
fn three_d_then_monochrome_10_bit_palette_predictor() {
    let spec = Spec {
        chroma_format_idc: 0,
        bit_depth_luma: 10,
        bit_depth_chroma: 9,
        vui: None,
        ext: Some(Ext {
            range: None,
            multilayer: Some(false),
            three_d: Some(Sps3dExtension {
                iv_di_mc_enabled_flag: [true, false],
                iv_mv_scal_enabled_flag: [false, true],
                log2_ivmc_sub_pb_size_minus3: 3,
                dbbp_enabled_flag: true,
                log2_texmc_sub_pb_size_minus3: 2,
                skip_intra_enabled_flag: true,
                ..Sps3dExtension::default()
            }),
            scc: Some(SpsSccExtension {
                sps_curr_pic_ref_enabled_flag: false,
                palette_mode_enabled_flag: true,
                palette_max_size: 64,
                delta_palette_max_predictor_size: 64,
                sps_palette_predictor_initializers_present_flag: true,
                sps_palette_predictor_initializers: vec![(0..128).map(|i| i * 8).collect()],
                motion_vector_resolution_control_idc: 2,
                intra_boundary_filtering_disabled_flag: true,
            }),
            four_bits: 0,
            data: Vec::new(),
        }),
        ..Spec::default()
    };
    let sps = parse(&spec).unwrap();
    check(&spec, &sps);
    let scc = sps.sps_extension.scc.as_ref().unwrap();
    assert_eq!(scc.sps_palette_predictor_initializers.len(), 1);
    assert_eq!(scc.sps_palette_predictor_initializers[0][127], 1016);
}

/// sps_extension_4bits != 0: the sps_extension_data_flag bits after the extensions are skipped,
/// whatever they hold.
#[test]
fn extension_data_after_the_extensions_is_skipped() {
    for data in [vec![true; 40], vec![false; 7], vec![true]] {
        let spec = Spec {
            ext: Some(Ext {
                range: Some(SpsRangeExtension {
                    cabac_bypass_alignment_enabled_flag: true,
                    ..SpsRangeExtension::default()
                }),
                four_bits: 0b0001,
                data,
                ..Ext::default()
            }),
            ..Spec::default()
        };
        check(&spec, &parse(&spec).unwrap());
    }
}

// ---------------------------------------------------------------------------
// Range checks: one above the maximum is rejected, the maximum is accepted
// ---------------------------------------------------------------------------

fn rejects(r: Result<Sps, HevcError>, field: &str) {
    match r {
        Err(HevcError::InvalidData(msg)) => assert!(msg.contains(field), "{msg}"),
        other => panic!("{field}: expected InvalidData, got {other:?}"),
    }
}

fn hrd_one_sub_layer(sub: SubLayerHrd) -> HrdParameters {
    HrdParameters {
        nal_hrd_parameters_present_flag: true,
        sub_layers: vec![sub],
        ..HrdParameters::default()
    }
}

#[test]
fn cpb_cnt_minus1_above_31_is_rejected() {
    let sub = SubLayerHrd {
        cpb_cnt_minus1: 32,
        nal: vec![CpbSpec::default(); 33],
        ..SubLayerHrd::default()
    };
    rejects(
        parse(&spec_with_hrd(hrd_one_sub_layer(sub), 0)),
        "cpb_cnt_minus1",
    );
}

#[test]
fn elemental_duration_above_2047_is_rejected() {
    let sub = SubLayerHrd {
        fixed_pic_rate_general_flag: true,
        fixed_pic_rate_within_cvs_flag: true,
        elemental_duration_in_tc_minus1: Some(2048),
        nal: vec![CpbSpec::default()],
        ..SubLayerHrd::default()
    };
    rejects(
        parse(&spec_with_hrd(hrd_one_sub_layer(sub), 0)),
        "elemental_duration_in_tc_minus1",
    );
}

#[test]
fn vui_ranges_are_checked() {
    let with_loc = |t, b| Spec {
        vui: Some(Vui {
            chroma_loc: Some((t, b)),
            ..Vui::default()
        }),
        ..Spec::default()
    };
    assert!(parse(&with_loc(5, 5)).is_ok());
    rejects(parse(&with_loc(6, 0)), "chroma_sample_loc_type_top_field");
    rejects(
        parse(&with_loc(0, 6)),
        "chroma_sample_loc_type_bottom_field",
    );

    let max = BitstreamRestriction {
        min_spatial_segmentation_idc: 4095,
        max_bytes_per_pic_denom: 16,
        max_bits_per_min_cu_denom: 16,
        log2_max_mv_length_horizontal: 15,
        log2_max_mv_length_vertical: 15,
        ..BitstreamRestriction::default()
    };
    let with_r = |r| Spec {
        vui: Some(Vui {
            restriction: Some(r),
            ..Vui::default()
        }),
        ..Spec::default()
    };
    assert!(parse(&with_r(max)).is_ok());
    for (field, r) in [
        (
            "min_spatial_segmentation_idc",
            BitstreamRestriction {
                min_spatial_segmentation_idc: 4096,
                ..max
            },
        ),
        (
            "max_bytes_per_pic_denom",
            BitstreamRestriction {
                max_bytes_per_pic_denom: 17,
                ..max
            },
        ),
        (
            "max_bits_per_min_cu_denom",
            BitstreamRestriction {
                max_bits_per_min_cu_denom: 17,
                ..max
            },
        ),
        (
            "log2_max_mv_length_horizontal",
            BitstreamRestriction {
                log2_max_mv_length_horizontal: 16,
                ..max
            },
        ),
        (
            "log2_max_mv_length_vertical",
            BitstreamRestriction {
                log2_max_mv_length_vertical: 16,
                ..max
            },
        ),
    ] {
        rejects(parse(&with_r(r)), field);
    }
}

fn spec_with_scc(scc: SpsSccExtension) -> Spec {
    Spec {
        ext: Some(Ext {
            scc: Some(scc),
            ..Ext::default()
        }),
        ..Spec::default()
    }
}

#[test]
fn palette_sizes_are_checked() {
    let palette = |max, delta, n: usize| SpsSccExtension {
        palette_mode_enabled_flag: true,
        palette_max_size: max,
        delta_palette_max_predictor_size: delta,
        sps_palette_predictor_initializers_present_flag: n > 0,
        sps_palette_predictor_initializers: if n > 0 {
            vec![vec![1; n]; 3]
        } else {
            Vec::new()
        },
        ..SpsSccExtension::default()
    };
    assert!(parse(&spec_with_scc(palette(64, 64, 128))).is_ok());
    assert!(parse(&spec_with_scc(palette(0, 0, 0))).is_ok());
    rejects(parse(&spec_with_scc(palette(65, 0, 0))), "palette_max_size");
    rejects(
        parse(&spec_with_scc(palette(10, 119, 0))),
        "delta_palette_max_predictor_size",
    );
    // PaletteMaxPredictorSize 7: at most 7 initializers
    assert!(parse(&spec_with_scc(palette(4, 3, 7))).is_ok());
    rejects(
        parse(&spec_with_scc(palette(4, 3, 8))),
        "sps_num_palette_predictor_initializers_minus1",
    );
    // PaletteMaxPredictorSize 0 with the initializers flag set: not even one is allowed
    let mut zero = palette(0, 0, 1);
    zero.sps_palette_predictor_initializers = vec![vec![0]; 3];
    rejects(
        parse(&spec_with_scc(zero)),
        "sps_num_palette_predictor_initializers_minus1",
    );
}

bitvue_test_alloc::install!();
