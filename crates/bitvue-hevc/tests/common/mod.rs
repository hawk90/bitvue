//! Test-side H.265 bit writer and parameter set writers (#1120).
//!
//! The writers follow FFmpeg's `cbs_h265_syntax_template.c` (the H.265 syntax tables), not
//! `bitvue_hevc`'s parsers, and log every element as FFmpeg's `trace_headers` names it
//! (`bit position`, `name`, `value`), so one writer gives two checks against a real clip: the
//! log against FFmpeg's trace, and the written bytes against the NAL unit's RBSP.
//!
//! The writers take the parsed structures as the values to write but derive every syntax
//! condition themselves (which elements are present, how many, how wide), so a wrong
//! derivation in the parser shows up as a different trace or different bits.
#![allow(dead_code)]
// The writers index syntax arrays the way the syntax tables do.
#![allow(clippy::needless_range_loop)]

pub mod hl;

use bitvue_hevc::hrd::{CpbSpec, HrdParameters};
use bitvue_hevc::vps::SubLayerProfileTierLevel;
use bitvue_hevc::{
    ChromaFormat, ScalingListData, ShortTermRefPicSet, Sps, SpsSccExtension, Vps, VuiParameters,
};

/// One traced syntax element: bit position in the NAL unit, name, value.
pub type TraceLine = (u64, String, i64);

/// MSB-first bit writer with an FFmpeg-style trace.
#[derive(Default, Clone)]
pub struct W {
    pub bits: Vec<bool>,
    pub log: Vec<TraceLine>,
}

impl W {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pos(&self) -> u64 {
        self.bits.len() as u64
    }

    pub fn aligned(&self) -> bool {
        self.bits.len().is_multiple_of(8)
    }

    fn raw(&mut self, n: u32, v: u64) {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
    }

    pub fn u(&mut self, name: impl Into<String>, n: u32, v: u64) {
        let name = name.into();
        assert!(
            n == 64 || v < (1u64 << n),
            "{name} = {v} does not fit u({n})"
        );
        let pos = self.pos();
        self.raw(n, v);
        self.log.push((pos, name, v as i64));
    }

    pub fn f(&mut self, name: impl Into<String>, b: bool) {
        self.u(name, 1, u64::from(b));
    }

    pub fn ue(&mut self, name: impl Into<String>, v: u64) {
        let pos = self.pos();
        let x = v + 1;
        let len = 64 - x.leading_zeros();
        self.raw(len - 1, 0);
        self.raw(len, x);
        self.log.push((pos, name.into(), v as i64));
    }

    pub fn se(&mut self, name: impl Into<String>, v: i64) {
        let pos = self.pos();
        let k = if v > 0 {
            2 * v as u64 - 1
        } else {
            (-2 * v) as u64
        };
        let x = k + 1;
        let len = 64 - x.leading_zeros();
        self.raw(len - 1, 0);
        self.raw(len, x);
        self.log.push((pos, name.into(), v));
    }

    /// Zero bits up to the byte boundary, each logged as `name`.
    pub fn align_zero(&mut self, name: &str) {
        while !self.aligned() {
            self.f(name, false);
        }
    }

    /// byte_alignment() (7.3.2.12).
    pub fn byte_alignment(&mut self) {
        self.f("alignment_bit_equal_to_one", true);
        self.align_zero("alignment_bit_equal_to_zero");
    }

    /// rbsp_trailing_bits() (7.3.2.11).
    pub fn trailing_bits(&mut self) {
        self.f("rbsp_stop_one_bit", true);
        self.align_zero("rbsp_alignment_zero_bit");
    }

    /// nal_unit_header() (7.3.1.2), in FFmpeg's element order.
    pub fn nal_header(&mut self, nal_unit_type: u8, nuh_layer_id: u8, temporal_id_plus1: u8) {
        self.f("forbidden_zero_bit", false);
        self.u("nal_unit_type", 6, u64::from(nal_unit_type));
        self.u("nuh_layer_id", 6, u64::from(nuh_layer_id));
        self.u("nuh_temporal_id_plus1", 3, u64::from(temporal_id_plus1));
    }

    /// extension_data(): each bit logged as `extension_data`, like FFmpeg.
    pub fn extension_data(&mut self, bits: &[bool]) {
        for &b in bits {
            self.f("extension_data", b);
        }
    }

    /// The bits as bytes, the last byte padded with zero bits.
    pub fn bytes(&self) -> Vec<u8> {
        self.bits
            .chunks(8)
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, b)| acc | (u8::from(*b) << (7 - i)))
            })
            .collect()
    }
}

/// `Ceil(Log2(x))`.
pub fn ceil_log2(x: u32) -> u32 {
    if x <= 1 {
        0
    } else {
        32 - (x - 1).leading_zeros()
    }
}

/// ChromaArrayType != 0: chroma syntax present.
pub fn has_chroma(sps: &Sps) -> bool {
    !sps.separate_colour_plane_flag && sps.chroma_format_idc != ChromaFormat::Monochrome
}

// ---------------------------------------------------------------------------
// profile_tier_level() (7.3.3)
// ---------------------------------------------------------------------------

/// The profile part of profile_tier_level() for the general profile or sub-layer `i`.
pub struct ProfileView {
    pub space: u8,
    pub tier: bool,
    pub idc: u8,
    pub compatibility: u32,
    pub source: [bool; 4],
    /// The 44 bits after the source flags.
    pub constraint_bits: u64,
}

/// From general_profile_space through general_inbld_flag / general_reserved_zero_bit, or the
/// sub_layer_ ones for `sub = Some(i)`.
fn write_profile(w: &mut W, p: &ProfileView, sub: Option<usize>) {
    let (prefix, idx) = match sub {
        None => ("general".to_string(), String::new()),
        Some(i) => ("sub_layer".to_string(), format!("[{i}]")),
    };
    w.u(
        format!("{prefix}_profile_space{idx}"),
        2,
        u64::from(p.space),
    );
    w.f(format!("{prefix}_tier_flag{idx}"), p.tier);
    w.u(format!("{prefix}_profile_idc{idx}"), 5, u64::from(p.idc));
    for j in 0..32 {
        w.f(
            format!("{prefix}_profile_compatibility_flag{idx}[{j}]"),
            (p.compatibility >> (31 - j)) & 1 == 1,
        );
    }
    for (name, v) in [
        "progressive_source_flag",
        "interlaced_source_flag",
        "non_packed_constraint_flag",
        "frame_only_constraint_flag",
    ]
    .iter()
    .zip(p.source)
    {
        w.f(format!("{prefix}_{name}{idx}"), v);
    }
    let compatible = |x: u32| u32::from(p.idc) == x || (p.compatibility >> (31 - x)) & 1 == 1;
    let mut left = 44u32;
    let mut take = |n: u32| {
        left -= n;
        (p.constraint_bits >> left) & ((1 << n) - 1)
    };
    let flag = |w: &mut W, name: &str, take: &mut dyn FnMut(u32) -> u64| {
        let v = take(1) == 1;
        w.f(format!("{prefix}_{name}{idx}"), v);
    };
    let fixed = |w: &mut W, name: &str, n: u32, take: &mut dyn FnMut(u32) -> u64| {
        let v = take(n);
        w.u(format!("{prefix}_{name}"), n, v);
    };
    if (4..=11).any(compatible) {
        for name in [
            "max_12bit_constraint_flag",
            "max_10bit_constraint_flag",
            "max_8bit_constraint_flag",
            "max_422chroma_constraint_flag",
            "max_420chroma_constraint_flag",
            "max_monochrome_constraint_flag",
            "intra_constraint_flag",
            "one_picture_only_constraint_flag",
            "lower_bit_rate_constraint_flag",
        ] {
            flag(w, name, &mut take);
        }
        if [5, 9, 10, 11].into_iter().any(compatible) {
            flag(w, "max_14bit_constraint_flag", &mut take);
            fixed(w, "reserved_zero_33bits", 24, &mut take);
            fixed(w, "reserved_zero_33bits", 9, &mut take);
        } else {
            fixed(w, "reserved_zero_34bits", 24, &mut take);
            fixed(w, "reserved_zero_34bits", 10, &mut take);
        }
    } else if compatible(2) {
        fixed(w, "reserved_zero_7bits", 7, &mut take);
        flag(w, "one_picture_only_constraint_flag", &mut take);
        // FFmpeg names these sub_layer_reserved_zero_43bits in the sub-layer branch.
        let name = if sub.is_some() {
            "reserved_zero_43bits"
        } else {
            "reserved_zero_35bits"
        };
        fixed(w, name, 24, &mut take);
        fixed(w, name, 11, &mut take);
    } else {
        fixed(w, "reserved_zero_43bits", 24, &mut take);
        fixed(w, "reserved_zero_43bits", 19, &mut take);
    }
    if [1, 2, 3, 4, 5, 9, 11].into_iter().any(compatible) {
        flag(w, "inbld_flag", &mut take);
    } else {
        fixed(w, "reserved_zero_bit", 1, &mut take);
    }
}

/// profile_tier_level( 1, maxNumSubLayersMinus1 ).
pub fn write_ptl(
    w: &mut W,
    general: &ProfileView,
    level_idc: u8,
    sub_layers: &[SubLayerProfileTierLevel],
    max_sub_layers_minus1: u8,
) {
    write_profile(w, general, None);
    w.u("general_level_idc", 8, u64::from(level_idc));
    let n = usize::from(max_sub_layers_minus1);
    for i in 0..n {
        w.f(
            format!("sub_layer_profile_present_flag[{i}]"),
            sub_layers[i].sub_layer_profile_present_flag,
        );
        w.f(
            format!("sub_layer_level_present_flag[{i}]"),
            sub_layers[i].sub_layer_level_present_flag,
        );
    }
    if n > 0 {
        for _ in n..8 {
            w.u("reserved_zero_2bits", 2, 0);
        }
    }
    for i in 0..n {
        let s = &sub_layers[i];
        if s.sub_layer_profile_present_flag {
            let view = ProfileView {
                space: s.sub_layer_profile_space,
                tier: s.sub_layer_tier_flag,
                idc: s.sub_layer_profile_idc,
                compatibility: s.sub_layer_profile_compatibility_flag,
                source: [
                    s.sub_layer_progressive_source_flag,
                    s.sub_layer_interlaced_source_flag,
                    s.sub_layer_non_packed_constraint_flag,
                    s.sub_layer_frame_only_constraint_flag,
                ],
                constraint_bits: s.sub_layer_constraint_flags,
            };
            write_profile(w, &view, Some(i));
        }
        if s.sub_layer_level_present_flag {
            w.u(
                format!("sub_layer_level_idc[{i}]"),
                8,
                u64::from(s.sub_layer_level_idc),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// hrd_parameters() (E.2.2) and vui_parameters() (E.2.1)
// ---------------------------------------------------------------------------

fn write_sub_layer_hrd(w: &mut W, specs: &[CpbSpec], cpb_cnt_minus1: u32, sub_pic: bool) {
    assert_eq!(specs.len(), cpb_cnt_minus1 as usize + 1);
    for (i, s) in specs.iter().enumerate() {
        w.ue(
            format!("bit_rate_value_minus1[{i}]"),
            u64::from(s.bit_rate_value_minus1),
        );
        w.ue(
            format!("cpb_size_value_minus1[{i}]"),
            u64::from(s.cpb_size_value_minus1),
        );
        if sub_pic {
            w.ue(
                format!("cpb_size_du_value_minus1[{i}]"),
                u64::from(s.cpb_size_du_value_minus1.unwrap()),
            );
            w.ue(
                format!("bit_rate_du_value_minus1[{i}]"),
                u64::from(s.bit_rate_du_value_minus1.unwrap()),
            );
        }
        w.f(format!("cbr_flag[{i}]"), s.cbr_flag);
    }
}

pub fn write_hrd(w: &mut W, h: &HrdParameters, common_inf: bool, max_sub_layers_minus1: u8) {
    if common_inf {
        w.f(
            "nal_hrd_parameters_present_flag",
            h.nal_hrd_parameters_present_flag,
        );
        w.f(
            "vcl_hrd_parameters_present_flag",
            h.vcl_hrd_parameters_present_flag,
        );
        if h.nal_hrd_parameters_present_flag || h.vcl_hrd_parameters_present_flag {
            w.f(
                "sub_pic_hrd_params_present_flag",
                h.sub_pic_hrd_params_present_flag,
            );
            if h.sub_pic_hrd_params_present_flag {
                w.u("tick_divisor_minus2", 8, u64::from(h.tick_divisor_minus2));
                w.u(
                    "du_cpb_removal_delay_increment_length_minus1",
                    5,
                    u64::from(h.du_cpb_removal_delay_increment_length_minus1),
                );
                w.f(
                    "sub_pic_cpb_params_in_pic_timing_sei_flag",
                    h.sub_pic_cpb_params_in_pic_timing_sei_flag,
                );
                w.u(
                    "dpb_output_delay_du_length_minus1",
                    5,
                    u64::from(h.dpb_output_delay_du_length_minus1),
                );
            }
            w.u("bit_rate_scale", 4, u64::from(h.bit_rate_scale));
            w.u("cpb_size_scale", 4, u64::from(h.cpb_size_scale));
            if h.sub_pic_hrd_params_present_flag {
                w.u("cpb_size_du_scale", 4, u64::from(h.cpb_size_du_scale));
            }
            w.u(
                "initial_cpb_removal_delay_length_minus1",
                5,
                u64::from(h.initial_cpb_removal_delay_length_minus1),
            );
            w.u(
                "au_cpb_removal_delay_length_minus1",
                5,
                u64::from(h.au_cpb_removal_delay_length_minus1),
            );
            w.u(
                "dpb_output_delay_length_minus1",
                5,
                u64::from(h.dpb_output_delay_length_minus1),
            );
        }
    }
    assert_eq!(h.sub_layers.len(), usize::from(max_sub_layers_minus1) + 1);
    for (i, s) in h.sub_layers.iter().enumerate() {
        w.f(
            format!("fixed_pic_rate_general_flag[{i}]"),
            s.fixed_pic_rate_general_flag,
        );
        if !s.fixed_pic_rate_general_flag {
            w.f(
                format!("fixed_pic_rate_within_cvs_flag[{i}]"),
                s.fixed_pic_rate_within_cvs_flag,
            );
        }
        if s.fixed_pic_rate_within_cvs_flag {
            w.ue(
                format!("elemental_duration_in_tc_minus1[{i}]"),
                u64::from(s.elemental_duration_in_tc_minus1.unwrap()),
            );
        } else {
            w.f(format!("low_delay_hrd_flag[{i}]"), s.low_delay_hrd_flag);
        }
        if !s.low_delay_hrd_flag {
            w.ue(format!("cpb_cnt_minus1[{i}]"), u64::from(s.cpb_cnt_minus1));
        }
        if h.nal_hrd_parameters_present_flag {
            write_sub_layer_hrd(
                w,
                &s.nal,
                s.cpb_cnt_minus1,
                h.sub_pic_hrd_params_present_flag,
            );
        }
        if h.vcl_hrd_parameters_present_flag {
            write_sub_layer_hrd(
                w,
                &s.vcl,
                s.cpb_cnt_minus1,
                h.sub_pic_hrd_params_present_flag,
            );
        }
    }
}

pub fn write_vui(w: &mut W, v: &VuiParameters, sps_max_sub_layers_minus1: u8) {
    w.f(
        "aspect_ratio_info_present_flag",
        v.aspect_ratio_info_present_flag,
    );
    if v.aspect_ratio_info_present_flag {
        let idc = v.aspect_ratio_idc.unwrap();
        w.u("aspect_ratio_idc", 8, u64::from(idc));
        if idc == 255 {
            w.u("sar_width", 16, u64::from(v.sar_width.unwrap()));
            w.u("sar_height", 16, u64::from(v.sar_height.unwrap()));
        }
    }
    w.f("overscan_info_present_flag", v.overscan_info_present_flag);
    if v.overscan_info_present_flag {
        w.f(
            "overscan_appropriate_flag",
            v.overscan_appropriate_flag.unwrap(),
        );
    }
    w.f(
        "video_signal_type_present_flag",
        v.video_signal_type_present_flag,
    );
    if v.video_signal_type_present_flag {
        w.u("video_format", 3, u64::from(v.video_format.unwrap()));
        w.f("video_full_range_flag", v.video_full_range_flag.unwrap());
        let colour = v.colour_description_present_flag.unwrap();
        w.f("colour_description_present_flag", colour);
        if colour {
            w.u(
                "colour_primaries",
                8,
                u64::from(v.colour_primaries.unwrap()),
            );
            w.u(
                "transfer_characteristics",
                8,
                u64::from(v.transfer_characteristics.unwrap()),
            );
            w.u(
                "matrix_coefficients",
                8,
                u64::from(v.matrix_coeffs.unwrap()),
            );
        }
    }
    w.f(
        "chroma_loc_info_present_flag",
        v.chroma_loc_info_present_flag,
    );
    if v.chroma_loc_info_present_flag {
        w.ue(
            "chroma_sample_loc_type_top_field",
            u64::from(v.chroma_sample_loc_type_top_field.unwrap()),
        );
        w.ue(
            "chroma_sample_loc_type_bottom_field",
            u64::from(v.chroma_sample_loc_type_bottom_field.unwrap()),
        );
    }
    w.f(
        "neutral_chroma_indication_flag",
        v.neutral_chroma_indication_flag,
    );
    w.f("field_seq_flag", v.field_seq_flag);
    w.f(
        "frame_field_info_present_flag",
        v.frame_field_info_present_flag,
    );
    w.f("default_display_window_flag", v.default_display_window_flag);
    if v.default_display_window_flag {
        w.ue(
            "def_disp_win_left_offset",
            u64::from(v.def_disp_win_left_offset),
        );
        w.ue(
            "def_disp_win_right_offset",
            u64::from(v.def_disp_win_right_offset),
        );
        w.ue(
            "def_disp_win_top_offset",
            u64::from(v.def_disp_win_top_offset),
        );
        w.ue(
            "def_disp_win_bottom_offset",
            u64::from(v.def_disp_win_bottom_offset),
        );
    }
    w.f("vui_timing_info_present_flag", v.timing_info_present_flag);
    if v.timing_info_present_flag {
        w.u(
            "vui_num_units_in_tick",
            32,
            u64::from(v.num_units_in_tick.unwrap()),
        );
        w.u("vui_time_scale", 32, u64::from(v.time_scale.unwrap()));
        w.f(
            "vui_poc_proportional_to_timing_flag",
            v.poc_proportional_to_timing_flag,
        );
        if v.poc_proportional_to_timing_flag {
            w.ue(
                "vui_num_ticks_poc_diff_one_minus1",
                u64::from(v.num_ticks_poc_diff_one_minus1.unwrap()),
            );
        }
        w.f(
            "vui_hrd_parameters_present_flag",
            v.hrd_parameters_present_flag,
        );
        if v.hrd_parameters_present_flag {
            write_hrd(
                w,
                v.hrd_parameters.as_ref().unwrap(),
                true,
                sps_max_sub_layers_minus1,
            );
        }
    }
    w.f("bitstream_restriction_flag", v.bitstream_restriction_flag);
    if v.bitstream_restriction_flag {
        let b = v.bitstream_restriction.unwrap();
        w.f("tiles_fixed_structure_flag", b.tiles_fixed_structure_flag);
        w.f(
            "motion_vectors_over_pic_boundaries_flag",
            b.motion_vectors_over_pic_boundaries_flag,
        );
        w.f(
            "restricted_ref_pic_lists_flag",
            b.restricted_ref_pic_lists_flag,
        );
        w.ue(
            "min_spatial_segmentation_idc",
            u64::from(b.min_spatial_segmentation_idc),
        );
        w.ue(
            "max_bytes_per_pic_denom",
            u64::from(b.max_bytes_per_pic_denom),
        );
        w.ue(
            "max_bits_per_min_cu_denom",
            u64::from(b.max_bits_per_min_cu_denom),
        );
        w.ue(
            "log2_max_mv_length_horizontal",
            u64::from(b.log2_max_mv_length_horizontal),
        );
        w.ue(
            "log2_max_mv_length_vertical",
            u64::from(b.log2_max_mv_length_vertical),
        );
    }
}

// ---------------------------------------------------------------------------
// video_parameter_set_rbsp() (7.3.2.1)
// ---------------------------------------------------------------------------

pub fn write_vps(w: &mut W, v: &Vps) {
    w.u(
        "vps_video_parameter_set_id",
        4,
        u64::from(v.vps_video_parameter_set_id),
    );
    w.f(
        "vps_base_layer_internal_flag",
        v.vps_base_layer_internal_flag,
    );
    w.f(
        "vps_base_layer_available_flag",
        v.vps_base_layer_available_flag,
    );
    w.u(
        "vps_max_layers_minus1",
        6,
        u64::from(v.vps_max_layers_minus1),
    );
    w.u(
        "vps_max_sub_layers_minus1",
        3,
        u64::from(v.vps_max_sub_layers_minus1),
    );
    w.f(
        "vps_temporal_id_nesting_flag",
        v.vps_temporal_id_nesting_flag,
    );
    w.u("vps_reserved_0xffff_16bits", 16, 0xffff);
    let p = &v.profile_tier_level;
    write_ptl(
        w,
        &ProfileView {
            space: p.general_profile_space,
            tier: p.general_tier_flag,
            idc: p.general_profile_idc,
            compatibility: p.general_profile_compatibility_flag,
            source: [
                p.general_progressive_source_flag,
                p.general_interlaced_source_flag,
                p.general_non_packed_constraint_flag,
                p.general_frame_only_constraint_flag,
            ],
            constraint_bits: p.general_constraint_flags,
        },
        p.general_level_idc,
        &p.sub_layer_profile_tier_level,
        v.vps_max_sub_layers_minus1,
    );
    w.f(
        "vps_sub_layer_ordering_info_present_flag",
        v.vps_sub_layer_ordering_info_present_flag,
    );
    let max = usize::from(v.vps_max_sub_layers_minus1);
    let start = if v.vps_sub_layer_ordering_info_present_flag {
        0
    } else {
        max
    };
    assert_eq!(v.vps_max_dec_pic_buffering_minus1.len(), max + 1 - start);
    for i in start..=max {
        let k = i - start;
        w.ue(
            format!("vps_max_dec_pic_buffering_minus1[{i}]"),
            u64::from(v.vps_max_dec_pic_buffering_minus1[k]),
        );
        w.ue(
            format!("vps_max_num_reorder_pics[{i}]"),
            u64::from(v.vps_max_num_reorder_pics[k]),
        );
        w.ue(
            format!("vps_max_latency_increase_plus1[{i}]"),
            u64::from(v.vps_max_latency_increase_plus1[k]),
        );
    }
    w.u("vps_max_layer_id", 6, u64::from(v.vps_max_layer_id));
    w.ue(
        "vps_num_layer_sets_minus1",
        u64::from(v.vps_num_layer_sets_minus1),
    );
    assert_eq!(
        v.layer_id_included_flag.len(),
        usize::from(v.vps_num_layer_sets_minus1)
    );
    for i in 1..=usize::from(v.vps_num_layer_sets_minus1) {
        for j in 0..=usize::from(v.vps_max_layer_id) {
            w.f(
                format!("layer_id_included_flag[{i}][{j}]"),
                v.layer_id_included_flag[i - 1][j],
            );
        }
    }
    w.f(
        "vps_timing_info_present_flag",
        v.vps_timing_info_present_flag,
    );
    if v.vps_timing_info_present_flag {
        let t = v.timing_info.as_ref().unwrap();
        w.u("vps_num_units_in_tick", 32, u64::from(t.num_units_in_tick));
        w.u("vps_time_scale", 32, u64::from(t.time_scale));
        w.f(
            "vps_poc_proportional_to_timing_flag",
            t.poc_proportional_to_timing_flag,
        );
        if t.poc_proportional_to_timing_flag {
            w.ue(
                "vps_num_ticks_poc_diff_one_minus1",
                u64::from(t.num_ticks_poc_diff_one_minus1),
            );
        }
        w.ue(
            "vps_num_hrd_parameters",
            u64::from(v.vps_num_hrd_parameters),
        );
        assert_eq!(v.hrd.len(), usize::from(v.vps_num_hrd_parameters));
        for (i, h) in v.hrd.iter().enumerate() {
            w.ue(
                format!("hrd_layer_set_idx[{i}]"),
                u64::from(h.hrd_layer_set_idx),
            );
            if i > 0 {
                w.f(format!("cprms_present_flag[{i}]"), h.cprms_present_flag);
            }
            write_hrd(
                w,
                &h.hrd_parameters,
                h.cprms_present_flag,
                v.vps_max_sub_layers_minus1,
            );
        }
    }
    w.f("vps_extension_flag", v.vps_extension_flag);
    if v.vps_extension_flag {
        w.extension_data(&v.vps_extension_data_flag);
    }
    w.trailing_bits();
}

// ---------------------------------------------------------------------------
// st_ref_pic_set() (7.3.7) and scaling_list_data() (7.3.4)
// ---------------------------------------------------------------------------

/// st_ref_pic_set(`idx`) with `sets` the SPS sets (the reference sets of a predicted one).
pub fn write_st_ref_pic_set(
    w: &mut W,
    set: &ShortTermRefPicSet,
    idx: usize,
    num_sets: usize,
    sets: &[ShortTermRefPicSet],
) {
    if idx != 0 {
        w.f(
            "inter_ref_pic_set_prediction_flag",
            set.inter_ref_pic_set_prediction_flag,
        );
    }
    if set.inter_ref_pic_set_prediction_flag {
        let p = set
            .prediction
            .as_ref()
            .expect("a predicted set keeps its prediction syntax");
        if idx == num_sets {
            w.ue("delta_idx_minus1", u64::from(p.delta_idx_minus1));
        }
        let reference = &sets[idx - (p.delta_idx_minus1 as usize + 1)];
        w.f("delta_rps_sign", p.delta_rps_sign);
        w.ue("abs_delta_rps_minus1", u64::from(p.abs_delta_rps_minus1));
        for j in 0..=reference.num_delta_pocs() {
            w.f(
                format!("used_by_curr_pic_flag[{j}]"),
                p.used_by_curr_pic_flag[j],
            );
            if !p.used_by_curr_pic_flag[j] {
                w.f(format!("use_delta_flag[{j}]"), p.use_delta_flag[j]);
            }
        }
    } else {
        w.ue("num_negative_pics", set.delta_poc_s0.len() as u64);
        w.ue("num_positive_pics", set.delta_poc_s1.len() as u64);
        let mut prev = 0i32;
        for (i, &d) in set.delta_poc_s0.iter().enumerate() {
            w.ue(format!("delta_poc_s0_minus1[{i}]"), (prev - d - 1) as u64);
            w.f(
                format!("used_by_curr_pic_s0_flag[{i}]"),
                set.used_by_curr_pic_s0[i],
            );
            prev = d;
        }
        prev = 0;
        for (i, &d) in set.delta_poc_s1.iter().enumerate() {
            w.ue(format!("delta_poc_s1_minus1[{i}]"), (d - prev - 1) as u64);
            w.f(
                format!("used_by_curr_pic_s1_flag[{i}]"),
                set.used_by_curr_pic_s1[i],
            );
            prev = d;
        }
    }
}

pub fn write_scaling_list_data(w: &mut W, d: &ScalingListData) {
    for size_id in 0..4 {
        let step = if size_id == 3 { 3 } else { 1 };
        for matrix_id in (0..6).step_by(step) {
            let mode = d.pred_mode_flag[size_id][matrix_id];
            w.f(
                format!("scaling_list_pred_mode_flag[{size_id}][{matrix_id}]"),
                mode,
            );
            if !mode {
                w.ue(
                    format!("scaling_list_pred_matrix_id_delta[{size_id}][{matrix_id}]"),
                    u64::from(d.pred_matrix_id_delta[size_id][matrix_id]),
                );
            } else {
                let n = 64.min(1 << (4 + (size_id << 1)));
                let mut next = 8i64;
                if size_id > 1 {
                    let dc = i64::from(d.dc[size_id - 2][matrix_id]);
                    w.se(
                        format!("scaling_list_dc_coef_minus8[{}][{matrix_id}]", size_id - 2),
                        dc - 8,
                    );
                    next = dc;
                }
                let list = &d.lists[size_id][matrix_id];
                assert_eq!(list.len(), n);
                for i in 0..n {
                    let v = i64::from(list[i]);
                    let delta = (v - next + 128).rem_euclid(256) - 128;
                    w.se(
                        format!("scaling_list_delta_coeff[{size_id}][{matrix_id}][{i}]"),
                        delta,
                    );
                    next = v;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// seq_parameter_set_rbsp() (7.3.2.2), nuh_layer_id 0
// ---------------------------------------------------------------------------

fn write_sps_scc_extension(w: &mut W, e: &SpsSccExtension, sps: &Sps) {
    w.f(
        "sps_curr_pic_ref_enabled_flag",
        e.sps_curr_pic_ref_enabled_flag,
    );
    w.f("palette_mode_enabled_flag", e.palette_mode_enabled_flag);
    if e.palette_mode_enabled_flag {
        w.ue("palette_max_size", u64::from(e.palette_max_size));
        w.ue(
            "delta_palette_max_predictor_size",
            u64::from(e.delta_palette_max_predictor_size),
        );
        w.f(
            "sps_palette_predictor_initializer_present_flag",
            e.sps_palette_predictor_initializers_present_flag,
        );
        if e.sps_palette_predictor_initializers_present_flag {
            let comps = if sps.chroma_format_idc == ChromaFormat::Monochrome {
                1
            } else {
                3
            };
            assert_eq!(e.sps_palette_predictor_initializers.len(), comps);
            let n = e.sps_palette_predictor_initializers[0].len();
            w.ue("sps_num_palette_predictor_initializer_minus1", n as u64 - 1);
            for comp in 0..comps {
                let bits = u32::from(if comp == 0 {
                    sps.bit_depth_luma()
                } else {
                    sps.bit_depth_chroma()
                });
                for i in 0..n {
                    w.u(
                        format!("sps_palette_predictor_initializers[{comp}][{i}]"),
                        bits,
                        u64::from(e.sps_palette_predictor_initializers[comp][i]),
                    );
                }
            }
        }
    }
    w.u(
        "motion_vector_resolution_control_idc",
        2,
        u64::from(e.motion_vector_resolution_control_idc),
    );
    w.f(
        "intra_boundary_filtering_disable_flag",
        e.intra_boundary_filtering_disabled_flag,
    );
}

pub fn write_sps(w: &mut W, s: &Sps) {
    w.u(
        "sps_video_parameter_set_id",
        4,
        u64::from(s.sps_video_parameter_set_id),
    );
    w.u(
        "sps_max_sub_layers_minus1",
        3,
        u64::from(s.sps_max_sub_layers_minus1),
    );
    w.f(
        "sps_temporal_id_nesting_flag",
        s.sps_temporal_id_nesting_flag,
    );
    let p = &s.profile_tier_level;
    write_ptl(
        w,
        &ProfileView {
            space: p.general_profile_space,
            tier: p.general_tier_flag,
            idc: p.general_profile_idc.idc(),
            compatibility: p.general_profile_compatibility_flags,
            source: [
                p.general_progressive_source_flag,
                p.general_interlaced_source_flag,
                p.general_non_packed_constraint_flag,
                p.general_frame_only_constraint_flag,
            ],
            constraint_bits: p.general_constraint_flags,
        },
        p.general_level_idc,
        &p.sub_layers,
        s.sps_max_sub_layers_minus1,
    );
    w.ue(
        "sps_seq_parameter_set_id",
        u64::from(s.sps_seq_parameter_set_id),
    );
    w.ue("chroma_format_idc", s.chroma_format_idc as u64);
    if s.chroma_format_idc == ChromaFormat::Chroma444 {
        w.f("separate_colour_plane_flag", s.separate_colour_plane_flag);
    }
    w.ue(
        "pic_width_in_luma_samples",
        u64::from(s.pic_width_in_luma_samples),
    );
    w.ue(
        "pic_height_in_luma_samples",
        u64::from(s.pic_height_in_luma_samples),
    );
    w.f("conformance_window_flag", s.conformance_window_flag);
    if s.conformance_window_flag {
        w.ue("conf_win_left_offset", u64::from(s.conf_win_left_offset));
        w.ue("conf_win_right_offset", u64::from(s.conf_win_right_offset));
        w.ue("conf_win_top_offset", u64::from(s.conf_win_top_offset));
        w.ue(
            "conf_win_bottom_offset",
            u64::from(s.conf_win_bottom_offset),
        );
    }
    w.ue("bit_depth_luma_minus8", u64::from(s.bit_depth_luma_minus8));
    w.ue(
        "bit_depth_chroma_minus8",
        u64::from(s.bit_depth_chroma_minus8),
    );
    w.ue(
        "log2_max_pic_order_cnt_lsb_minus4",
        u64::from(s.log2_max_pic_order_cnt_lsb_minus4),
    );
    w.f(
        "sps_sub_layer_ordering_info_present_flag",
        s.sps_sub_layer_ordering_info_present_flag,
    );
    let max = usize::from(s.sps_max_sub_layers_minus1);
    let start = if s.sps_sub_layer_ordering_info_present_flag {
        0
    } else {
        max
    };
    for i in start..=max {
        w.ue(
            format!("sps_max_dec_pic_buffering_minus1[{i}]"),
            u64::from(s.sps_max_dec_pic_buffering_minus1[i]),
        );
        w.ue(
            format!("sps_max_num_reorder_pics[{i}]"),
            u64::from(s.sps_max_num_reorder_pics[i]),
        );
        w.ue(
            format!("sps_max_latency_increase_plus1[{i}]"),
            u64::from(s.sps_max_latency_increase_plus1[i]),
        );
    }
    w.ue(
        "log2_min_luma_coding_block_size_minus3",
        u64::from(s.log2_min_luma_coding_block_size_minus3),
    );
    w.ue(
        "log2_diff_max_min_luma_coding_block_size",
        u64::from(s.log2_diff_max_min_luma_coding_block_size),
    );
    w.ue(
        "log2_min_luma_transform_block_size_minus2",
        u64::from(s.log2_min_luma_transform_block_size_minus2),
    );
    w.ue(
        "log2_diff_max_min_luma_transform_block_size",
        u64::from(s.log2_diff_max_min_luma_transform_block_size),
    );
    w.ue(
        "max_transform_hierarchy_depth_inter",
        u64::from(s.max_transform_hierarchy_depth_inter),
    );
    w.ue(
        "max_transform_hierarchy_depth_intra",
        u64::from(s.max_transform_hierarchy_depth_intra),
    );
    w.f("scaling_list_enabled_flag", s.scaling_list_enabled_flag);
    if s.scaling_list_enabled_flag {
        w.f(
            "sps_scaling_list_data_present_flag",
            s.scaling_list_data.is_some(),
        );
        if let Some(d) = &s.scaling_list_data {
            write_scaling_list_data(w, d);
        }
    }
    w.f("amp_enabled_flag", s.amp_enabled_flag);
    w.f(
        "sample_adaptive_offset_enabled_flag",
        s.sample_adaptive_offset_enabled_flag,
    );
    w.f("pcm_enabled_flag", s.pcm_enabled_flag);
    if s.pcm_enabled_flag {
        let pcm = s.pcm.unwrap();
        w.u(
            "pcm_sample_bit_depth_luma_minus1",
            4,
            u64::from(pcm.pcm_sample_bit_depth_luma_minus1),
        );
        w.u(
            "pcm_sample_bit_depth_chroma_minus1",
            4,
            u64::from(pcm.pcm_sample_bit_depth_chroma_minus1),
        );
        w.ue(
            "log2_min_pcm_luma_coding_block_size_minus3",
            u64::from(pcm.log2_min_pcm_luma_coding_block_size_minus3),
        );
        w.ue(
            "log2_diff_max_min_pcm_luma_coding_block_size",
            u64::from(pcm.log2_diff_max_min_pcm_luma_coding_block_size),
        );
        w.f(
            "pcm_loop_filter_disabled_flag",
            pcm.pcm_loop_filter_disabled_flag,
        );
    }
    let num_sets = usize::from(s.num_short_term_ref_pic_sets);
    w.ue("num_short_term_ref_pic_sets", num_sets as u64);
    assert_eq!(s.st_ref_pic_sets.len(), num_sets);
    for (i, set) in s.st_ref_pic_sets.iter().enumerate() {
        write_st_ref_pic_set(w, set, i, num_sets, &s.st_ref_pic_sets);
    }
    w.f(
        "long_term_ref_pics_present_flag",
        s.long_term_ref_pics_present_flag,
    );
    if s.long_term_ref_pics_present_flag {
        w.ue(
            "num_long_term_ref_pics_sps",
            u64::from(s.num_long_term_ref_pics_sps),
        );
        for i in 0..usize::from(s.num_long_term_ref_pics_sps) {
            w.u(
                format!("lt_ref_pic_poc_lsb_sps[{i}]"),
                u32::from(s.log2_max_pic_order_cnt_lsb_minus4) + 4,
                u64::from(s.lt_ref_pic_poc_lsb_sps[i]),
            );
            w.f(
                format!("used_by_curr_pic_lt_sps_flag[{i}]"),
                s.used_by_curr_pic_lt_sps_flag[i],
            );
        }
    }
    w.f(
        "sps_temporal_mvp_enabled_flag",
        s.sps_temporal_mvp_enabled_flag,
    );
    w.f(
        "strong_intra_smoothing_enabled_flag",
        s.strong_intra_smoothing_enabled_flag,
    );
    w.f("vui_parameters_present_flag", s.vui_parameters_present_flag);
    if s.vui_parameters_present_flag {
        write_vui(
            w,
            s.vui_parameters.as_ref().unwrap(),
            s.sps_max_sub_layers_minus1,
        );
    }
    let e = &s.sps_extension;
    w.f("sps_extension_present_flag", e.sps_extension_present_flag);
    if e.sps_extension_present_flag {
        w.f("sps_range_extension_flag", e.sps_range_extension_flag);
        w.f(
            "sps_multilayer_extension_flag",
            e.sps_multilayer_extension_flag,
        );
        w.f("sps_3d_extension_flag", e.sps_3d_extension_flag);
        w.f("sps_scc_extension_flag", e.sps_scc_extension_flag);
        w.u("sps_extension_4bits", 4, u64::from(e.sps_extension_4bits));
    }
    if e.sps_range_extension_flag {
        let r = e.range.unwrap();
        for (name, v) in [
            (
                "transform_skip_rotation_enabled_flag",
                r.transform_skip_rotation_enabled_flag,
            ),
            (
                "transform_skip_context_enabled_flag",
                r.transform_skip_context_enabled_flag,
            ),
            ("implicit_rdpcm_enabled_flag", r.implicit_rdpcm_enabled_flag),
            ("explicit_rdpcm_enabled_flag", r.explicit_rdpcm_enabled_flag),
            (
                "extended_precision_processing_flag",
                r.extended_precision_processing_flag,
            ),
            (
                "intra_smoothing_disabled_flag",
                r.intra_smoothing_disabled_flag,
            ),
            (
                "high_precision_offsets_enabled_flag",
                r.high_precision_offsets_enabled_flag,
            ),
            (
                "persistent_rice_adaptation_enabled_flag",
                r.persistent_rice_adaptation_enabled_flag,
            ),
            (
                "cabac_bypass_alignment_enabled_flag",
                r.cabac_bypass_alignment_enabled_flag,
            ),
        ] {
            w.f(name, v);
        }
    }
    if e.sps_multilayer_extension_flag {
        w.f(
            "inter_view_mv_vert_constraint_flag",
            e.inter_view_mv_vert_constraint_flag.unwrap(),
        );
    }
    assert!(
        !e.sps_3d_extension_flag,
        "FFmpeg does not read sps_3d_extension()"
    );
    if e.sps_scc_extension_flag {
        write_sps_scc_extension(w, e.scc.as_ref().unwrap(), s);
    }
    if e.sps_extension_4bits != 0 {
        w.extension_data(&e.sps_extension_data_flag);
    }
    w.trailing_bits();
}

// ---------------------------------------------------------------------------
// The FFmpeg trace fixtures of scripts/hevc_trace_fixture.py
// ---------------------------------------------------------------------------

/// One traced NAL unit (index in `parse_nal_units` order): kind, whether FFmpeg failed to read
/// the unit (after its header, see the fixture script), and its lines.
pub struct TraceBlock {
    pub nal_index: usize,
    pub kind: String,
    pub failed: bool,
    pub lines: Vec<TraceLine>,
}

pub fn read_trace_fixture(text: &str) -> Vec<TraceBlock> {
    let mut out: Vec<TraceBlock> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.first() == Some(&"@") {
            out.push(TraceBlock {
                nal_index: parts[1].parse().unwrap(),
                kind: parts[2].to_string(),
                failed: parts.get(3) == Some(&"failed"),
                lines: Vec::new(),
            });
        } else if parts.len() == 3 {
            out.last_mut().unwrap().lines.push((
                parts[0].parse().unwrap(),
                parts[1].to_string(),
                parts[2].parse().unwrap(),
            ));
        }
    }
    out
}

/// First differing line of two traces, for a readable assertion message.
pub fn first_trace_difference(got: &[TraceLine], want: &[TraceLine]) -> Option<String> {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        if g != w {
            return Some(format!("line {i}: got {g:?}, FFmpeg {w:?}"));
        }
    }
    if got.len() != want.len() {
        return Some(format!(
            "length: got {} lines, FFmpeg {} (next got {:?}, next FFmpeg {:?})",
            got.len(),
            want.len(),
            got.get(want.len()),
            want.get(got.len())
        ));
    }
    None
}
