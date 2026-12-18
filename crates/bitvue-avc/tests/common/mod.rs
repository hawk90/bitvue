//! Test-side H.264 bit writer and header writers (#1119).
//!
//! The writers follow FFmpeg's `cbs_h264_syntax_template.c` (the H.264 syntax tables of
//! 7.3.2.1.1, 7.3.2.2 and 7.3.3), not `bitvue_avc`'s parsers, and log every element as FFmpeg's
//! `trace_headers` names it (`bit position`, `name`, `value`), so one writer gives two checks:
//! the log against FFmpeg's trace of a real clip, and the written bytes against the clip's RBSP.
//! The writers take the parsed structures as the values to write but derive every syntax
//! condition themselves (ChromaArrayType, which slice fields are present), so a wrong
//! derivation in the parser shows up as a different trace or different bits.
#![allow(dead_code)]

use bitvue_avc::slice::{PredWeight, RefPicListModification};
use bitvue_avc::sps::{HrdParameters, VuiParameters};
use bitvue_avc::{ChromaFormat, NalUnitType, Pps, SliceHeader, Sps};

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
        let k = if v > 0 {
            2 * v as u64 - 1
        } else {
            (-2 * v) as u64
        };
        let pos = self.pos();
        let x = k + 1;
        let len = 64 - x.leading_zeros();
        self.raw(len - 1, 0);
        self.raw(len, x);
        self.log.push((pos, name.into(), v));
    }

    /// rbsp_trailing_bits().
    pub fn trailing_bits(&mut self) {
        self.f("rbsp_stop_one_bit", true);
        while !self.aligned() {
            self.f("rbsp_alignment_zero_bit", false);
        }
    }

    /// nal_unit_header() of a NAL unit type without extension (7.3.1).
    pub fn nal_header(&mut self, nal_ref_idc: u8, nal_unit_type: NalUnitType) {
        self.f("forbidden_zero_bit", false);
        self.u("nal_ref_idc", 2, u64::from(nal_ref_idc));
        self.u("nal_unit_type", 5, nal_unit_type as u64);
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

/// Insert emulation prevention bytes (7.4.1) into a NAL unit.
pub fn add_emulation_prevention(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len() + 4);
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// NAL units (with headers, RBSP form) as an Annex B byte stream.
pub fn annex_b(nals: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for n in nals {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend(add_emulation_prevention(n));
    }
    out
}

/// MSB-first bits of `bytes`, the first `n` of them.
pub fn bits_of(bytes: &[u8], n: usize) -> Vec<bool> {
    (0..n)
        .map(|i| (bytes[i / 8] >> (7 - i % 8)) & 1 == 1)
        .collect()
}

/// The profile_idc values whose SPS carries chroma_format_idc and the fields after it
/// (7.3.2.1.1).
pub const CHROMA_INFO_PROFILES: [u8; 13] =
    [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

/// `count` `{prefix}_scaling_list_present_flag[i]` and the lists present (7.3.2.1.1, 7.3.2.2):
/// a list's delta_scale values as kept, which must end where nextScale becomes 0 or at the
/// list's size.
pub fn write_scaling_lists(w: &mut W, prefix: &str, count: usize, lists: &[Option<Vec<i32>>]) {
    assert_eq!(lists.len(), count, "{prefix} scaling lists");
    for (i, list) in lists.iter().enumerate() {
        w.f(
            format!("{prefix}_scaling_list_present_flag[{i}]"),
            list.is_some(),
        );
        let Some(deltas) = list else { continue };
        let size = if i < 6 { 16 } else { 64 };
        let mut scale = 8;
        for (j, d) in deltas.iter().enumerate() {
            assert!(
                scale != 0 && j < size,
                "{prefix} list {i}: delta {j} past the end"
            );
            w.se(format!("delta_scale[{j}]"), (*d).into());
            scale = (scale + d + 256) % 256;
        }
        assert!(
            scale == 0 || deltas.len() == size,
            "{prefix} list {i}: cut short"
        );
    }
}

/// `hrd_parameters()` (E.1.2).
pub fn write_hrd(w: &mut W, h: &HrdParameters) {
    w.ue("cpb_cnt_minus1", h.cpb_cnt_minus1.into());
    w.u("bit_rate_scale", 4, h.bit_rate_scale.into());
    w.u("cpb_size_scale", 4, h.cpb_size_scale.into());
    let n = h.cpb_cnt_minus1 as usize + 1;
    assert_eq!(
        (
            h.bit_rate_value_minus1.len(),
            h.cpb_size_value_minus1.len(),
            h.cbr_flag.len()
        ),
        (n, n, n)
    );
    for i in 0..n {
        w.ue(
            format!("bit_rate_value_minus1[{i}]"),
            h.bit_rate_value_minus1[i].into(),
        );
        w.ue(
            format!("cpb_size_value_minus1[{i}]"),
            h.cpb_size_value_minus1[i].into(),
        );
        w.f(format!("cbr_flag[{i}]"), h.cbr_flag[i]);
    }
    w.u(
        "initial_cpb_removal_delay_length_minus1",
        5,
        h.initial_cpb_removal_delay_length_minus1.into(),
    );
    w.u(
        "cpb_removal_delay_length_minus1",
        5,
        h.cpb_removal_delay_length_minus1.into(),
    );
    w.u(
        "dpb_output_delay_length_minus1",
        5,
        h.dpb_output_delay_length_minus1.into(),
    );
    w.u("time_offset_length", 5, h.time_offset_length.into());
}

/// `seq_parameter_set_rbsp()` with its NAL unit header. The parser does not keep
/// reserved_zero_2bits (written 0).
pub fn write_sps(w: &mut W, nal_ref_idc: u8, s: &Sps) {
    w.nal_header(nal_ref_idc, NalUnitType::Sps);
    let profile_idc = s.profile_idc as u8;
    w.u("profile_idc", 8, profile_idc.into());
    w.f("constraint_set0_flag", s.constraint_set0_flag);
    w.f("constraint_set1_flag", s.constraint_set1_flag);
    w.f("constraint_set2_flag", s.constraint_set2_flag);
    w.f("constraint_set3_flag", s.constraint_set3_flag);
    w.f("constraint_set4_flag", s.constraint_set4_flag);
    w.f("constraint_set5_flag", s.constraint_set5_flag);
    w.u("reserved_zero_2bits", 2, 0);
    w.u("level_idc", 8, s.level_idc.into());
    w.ue("seq_parameter_set_id", s.seq_parameter_set_id.into());
    if CHROMA_INFO_PROFILES.contains(&profile_idc) {
        w.ue("chroma_format_idc", s.chroma_format_idc as u64);
        if s.chroma_format_idc == ChromaFormat::Yuv444 {
            w.f("separate_colour_plane_flag", s.separate_colour_plane_flag);
        }
        w.ue("bit_depth_luma_minus8", s.bit_depth_luma_minus8.into());
        w.ue("bit_depth_chroma_minus8", s.bit_depth_chroma_minus8.into());
        w.f(
            "qpprime_y_zero_transform_bypass_flag",
            s.qpprime_y_zero_transform_bypass_flag,
        );
        w.f(
            "seq_scaling_matrix_present_flag",
            s.seq_scaling_matrix_present_flag,
        );
        if s.seq_scaling_matrix_present_flag {
            let n = if s.chroma_format_idc == ChromaFormat::Yuv444 {
                12
            } else {
                8
            };
            write_scaling_lists(w, "seq", n, &s.seq_scaling_lists);
        }
    }
    w.ue(
        "log2_max_frame_num_minus4",
        s.log2_max_frame_num_minus4.into(),
    );
    w.ue("pic_order_cnt_type", s.pic_order_cnt_type.into());
    match s.pic_order_cnt_type {
        0 => w.ue(
            "log2_max_pic_order_cnt_lsb_minus4",
            s.log2_max_pic_order_cnt_lsb_minus4.into(),
        ),
        1 => {
            w.f(
                "delta_pic_order_always_zero_flag",
                s.delta_pic_order_always_zero_flag,
            );
            w.se("offset_for_non_ref_pic", s.offset_for_non_ref_pic.into());
            w.se(
                "offset_for_top_to_bottom_field",
                s.offset_for_top_to_bottom_field.into(),
            );
            w.ue(
                "num_ref_frames_in_pic_order_cnt_cycle",
                s.num_ref_frames_in_pic_order_cnt_cycle.into(),
            );
            assert_eq!(
                s.offset_for_ref_frame.len(),
                usize::from(s.num_ref_frames_in_pic_order_cnt_cycle)
            );
            for (i, o) in s.offset_for_ref_frame.iter().enumerate() {
                w.se(format!("offset_for_ref_frame[{i}]"), (*o).into());
            }
        }
        _ => {}
    }
    w.ue("max_num_ref_frames", s.max_num_ref_frames.into());
    w.f(
        "gaps_in_frame_num_allowed_flag",
        s.gaps_in_frame_num_value_allowed_flag,
    );
    w.ue("pic_width_in_mbs_minus1", s.pic_width_in_mbs_minus1.into());
    w.ue(
        "pic_height_in_map_units_minus1",
        s.pic_height_in_map_units_minus1.into(),
    );
    w.f("frame_mbs_only_flag", s.frame_mbs_only_flag);
    if !s.frame_mbs_only_flag {
        w.f(
            "mb_adaptive_frame_field_flag",
            s.mb_adaptive_frame_field_flag,
        );
    }
    w.f("direct_8x8_inference_flag", s.direct_8x8_inference_flag);
    w.f("frame_cropping_flag", s.frame_cropping_flag);
    if s.frame_cropping_flag {
        w.ue("frame_crop_left_offset", s.frame_crop_left_offset.into());
        w.ue("frame_crop_right_offset", s.frame_crop_right_offset.into());
        w.ue("frame_crop_top_offset", s.frame_crop_top_offset.into());
        w.ue(
            "frame_crop_bottom_offset",
            s.frame_crop_bottom_offset.into(),
        );
    }
    w.f("vui_parameters_present_flag", s.vui_parameters_present_flag);
    if s.vui_parameters_present_flag {
        write_vui(w, s.vui_parameters.as_ref().expect("VUI present"));
    }
    w.trailing_bits();
}

/// `vui_parameters()` (E.1.1).
pub fn write_vui(w: &mut W, v: &VuiParameters) {
    w.f(
        "aspect_ratio_info_present_flag",
        v.aspect_ratio_info_present_flag,
    );
    if v.aspect_ratio_info_present_flag {
        w.u("aspect_ratio_idc", 8, v.aspect_ratio_idc.into());
        if v.aspect_ratio_idc == 255 {
            w.u("sar_width", 16, v.sar_width.into());
            w.u("sar_height", 16, v.sar_height.into());
        }
    }
    w.f("overscan_info_present_flag", v.overscan_info_present_flag);
    if v.overscan_info_present_flag {
        w.f("overscan_appropriate_flag", v.overscan_appropriate_flag);
    }
    w.f(
        "video_signal_type_present_flag",
        v.video_signal_type_present_flag,
    );
    if v.video_signal_type_present_flag {
        w.u("video_format", 3, v.video_format.into());
        w.f("video_full_range_flag", v.video_full_range_flag);
        w.f(
            "colour_description_present_flag",
            v.colour_description_present_flag,
        );
        if v.colour_description_present_flag {
            w.u("colour_primaries", 8, v.colour_primaries.into());
            w.u(
                "transfer_characteristics",
                8,
                v.transfer_characteristics.into(),
            );
            w.u("matrix_coefficients", 8, v.matrix_coefficients.into());
        }
    }
    w.f(
        "chroma_loc_info_present_flag",
        v.chroma_loc_info_present_flag,
    );
    if v.chroma_loc_info_present_flag {
        w.ue(
            "chroma_sample_loc_type_top_field",
            v.chroma_sample_loc_type_top_field.into(),
        );
        w.ue(
            "chroma_sample_loc_type_bottom_field",
            v.chroma_sample_loc_type_bottom_field.into(),
        );
    }
    w.f("timing_info_present_flag", v.timing_info_present_flag);
    if v.timing_info_present_flag {
        w.u("num_units_in_tick", 32, v.num_units_in_tick.into());
        w.u("time_scale", 32, v.time_scale.into());
        w.f("fixed_frame_rate_flag", v.fixed_frame_rate_flag);
    }
    w.f(
        "nal_hrd_parameters_present_flag",
        v.nal_hrd_parameters_present_flag,
    );
    if v.nal_hrd_parameters_present_flag {
        write_hrd(w, v.nal_hrd_parameters.as_ref().expect("NAL HRD kept"));
    }
    w.f(
        "vcl_hrd_parameters_present_flag",
        v.vcl_hrd_parameters_present_flag,
    );
    if v.vcl_hrd_parameters_present_flag {
        write_hrd(w, v.vcl_hrd_parameters.as_ref().expect("VCL HRD kept"));
    }
    if v.nal_hrd_parameters_present_flag || v.vcl_hrd_parameters_present_flag {
        w.f("low_delay_hrd_flag", v.low_delay_hrd_flag);
    }
    w.f("pic_struct_present_flag", v.pic_struct_present_flag);
    w.f("bitstream_restriction_flag", v.bitstream_restriction_flag);
    if v.bitstream_restriction_flag {
        w.f(
            "motion_vectors_over_pic_boundaries_flag",
            v.motion_vectors_over_pic_boundaries_flag,
        );
        w.ue("max_bytes_per_pic_denom", v.max_bytes_per_pic_denom.into());
        w.ue("max_bits_per_mb_denom", v.max_bits_per_mb_denom.into());
        w.ue(
            "log2_max_mv_length_horizontal",
            v.log2_max_mv_length_horizontal.into(),
        );
        w.ue(
            "log2_max_mv_length_vertical",
            v.log2_max_mv_length_vertical.into(),
        );
        w.ue("max_num_reorder_frames", v.max_num_reorder_frames.into());
        w.ue("max_dec_frame_buffering", v.max_dec_frame_buffering.into());
    }
}

/// `pic_parameter_set_rbsp()` with its NAL unit header, for an SPS of `chroma_format_idc`. Like
/// FFmpeg's writer, the fields after redundant_pic_cnt_present_flag are written when one of
/// them differs from its inferred value.
pub fn write_pps(w: &mut W, nal_ref_idc: u8, p: &Pps, chroma_format_idc: ChromaFormat) {
    w.nal_header(nal_ref_idc, NalUnitType::Pps);
    w.ue("pic_parameter_set_id", p.pic_parameter_set_id.into());
    w.ue("seq_parameter_set_id", p.seq_parameter_set_id.into());
    w.f("entropy_coding_mode_flag", p.entropy_coding_mode_flag);
    w.f(
        "bottom_field_pic_order_in_frame_present_flag",
        p.bottom_field_pic_order_in_frame_present_flag,
    );
    w.ue("num_slice_groups_minus1", p.num_slice_groups_minus1.into());
    assert_eq!(
        p.num_slice_groups_minus1, 0,
        "the parser does not keep the slice group map"
    );
    w.ue(
        "num_ref_idx_l0_default_active_minus1",
        p.num_ref_idx_l0_default_active_minus1.into(),
    );
    w.ue(
        "num_ref_idx_l1_default_active_minus1",
        p.num_ref_idx_l1_default_active_minus1.into(),
    );
    w.f("weighted_pred_flag", p.weighted_pred_flag);
    w.u("weighted_bipred_idc", 2, p.weighted_bipred_idc.into());
    w.se("pic_init_qp_minus26", p.pic_init_qp_minus26.into());
    w.se("pic_init_qs_minus26", p.pic_init_qs_minus26.into());
    w.se("chroma_qp_index_offset", p.chroma_qp_index_offset.into());
    w.f(
        "deblocking_filter_control_present_flag",
        p.deblocking_filter_control_present_flag,
    );
    w.f("constrained_intra_pred_flag", p.constrained_intra_pred_flag);
    w.f(
        "redundant_pic_cnt_present_flag",
        p.redundant_pic_cnt_present_flag,
    );
    if p.transform_8x8_mode_flag
        || p.pic_scaling_matrix_present_flag
        || p.second_chroma_qp_index_offset != p.chroma_qp_index_offset
    {
        w.f("transform_8x8_mode_flag", p.transform_8x8_mode_flag);
        w.f(
            "pic_scaling_matrix_present_flag",
            p.pic_scaling_matrix_present_flag,
        );
        if p.pic_scaling_matrix_present_flag {
            let per_8x8 = if chroma_format_idc == ChromaFormat::Yuv444 {
                6
            } else {
                2
            };
            let n = 6 + per_8x8 * usize::from(p.transform_8x8_mode_flag);
            write_scaling_lists(w, "pic", n, &p.pic_scaling_lists);
        }
        w.se(
            "second_chroma_qp_index_offset",
            p.second_chroma_qp_index_offset.into(),
        );
    }
    w.trailing_bits();
}

fn write_modification(w: &mut W, m: &RefPicListModification) {
    for &(idc, value) in &m.modifications {
        w.ue("modification_of_pic_nums_idc", idc.into());
        match idc {
            0 | 1 => w.ue("abs_diff_pic_num_minus1", value.into()),
            2 => w.ue("long_term_pic_num", value.into()),
            _ => panic!("modification_of_pic_nums_idc {idc} kept with a value"),
        }
    }
    w.ue("modification_of_pic_nums_idc", 3);
}

fn write_weights(w: &mut W, list: u8, n: u32, entries: &[PredWeight], chroma: bool) {
    assert_eq!(entries.len(), n as usize + 1, "l{list} weight entries");
    for (i, e) in entries.iter().enumerate() {
        w.f(format!("luma_weight_l{list}_flag[{i}]"), e.luma_weight_flag);
        if e.luma_weight_flag {
            w.se(format!("luma_weight_l{list}[{i}]"), e.luma_weight.into());
            w.se(format!("luma_offset_l{list}[{i}]"), e.luma_offset.into());
        }
        if chroma {
            w.f(
                format!("chroma_weight_l{list}_flag[{i}]"),
                e.chroma_weight_flag,
            );
            if e.chroma_weight_flag {
                for j in 0..2 {
                    w.se(
                        format!("chroma_weight_l{list}[{i}][{j}]"),
                        e.chroma_weight[j].into(),
                    );
                    w.se(
                        format!("chroma_offset_l{list}[{i}][{j}]"),
                        e.chroma_offset[j].into(),
                    );
                }
            }
        }
    }
}

/// `slice_header()` of a NAL unit type 1 or 5 slice with its NAL unit header, then FFmpeg's
/// cabac_alignment_one_bit up to the byte boundary for a CABAC slice. Returns the bit position
/// where slice_header() ends.
pub fn write_slice_header(
    w: &mut W,
    nal_ref_idc: u8,
    nal_unit_type: NalUnitType,
    sps: &Sps,
    pps: &Pps,
    h: &SliceHeader,
) -> u64 {
    w.nal_header(nal_ref_idc, nal_unit_type);
    let idr = nal_unit_type == NalUnitType::IdrSlice;
    let st = h.slice_type_raw % 5;
    let (p, b, i, sp, si) = (st == 0, st == 1, st == 2, st == 3, st == 4);
    w.ue("first_mb_in_slice", h.first_mb_in_slice.into());
    w.ue("slice_type", h.slice_type_raw.into());
    w.ue("pic_parameter_set_id", h.pic_parameter_set_id.into());
    if sps.separate_colour_plane_flag {
        w.u("colour_plane_id", 2, h.colour_plane_id.into());
    }
    w.u(
        "frame_num",
        u32::from(sps.log2_max_frame_num_minus4) + 4,
        h.frame_num.into(),
    );
    if !sps.frame_mbs_only_flag {
        w.f("field_pic_flag", h.field_pic_flag);
        if h.field_pic_flag {
            w.f("bottom_field_flag", h.bottom_field_flag);
        }
    }
    if idr {
        w.ue("idr_pic_id", h.idr_pic_id.into());
    }
    let bottom_delta = pps.bottom_field_pic_order_in_frame_present_flag && !h.field_pic_flag;
    if sps.pic_order_cnt_type == 0 {
        w.u(
            "pic_order_cnt_lsb",
            u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4,
            h.pic_order_cnt_lsb.into(),
        );
        if bottom_delta {
            w.se(
                "delta_pic_order_cnt_bottom",
                h.delta_pic_order_cnt_bottom.into(),
            );
        }
    }
    if sps.pic_order_cnt_type == 1 && !sps.delta_pic_order_always_zero_flag {
        w.se("delta_pic_order_cnt[0]", h.delta_pic_order_cnt[0].into());
        if bottom_delta {
            w.se("delta_pic_order_cnt[1]", h.delta_pic_order_cnt[1].into());
        }
    }
    if pps.redundant_pic_cnt_present_flag {
        w.ue("redundant_pic_cnt", h.redundant_pic_cnt.into());
    }
    if b {
        w.f("direct_spatial_mv_pred_flag", h.direct_spatial_mv_pred_flag);
    }
    if p || sp || b {
        w.f(
            "num_ref_idx_active_override_flag",
            h.num_ref_idx_active_override_flag,
        );
        if h.num_ref_idx_active_override_flag {
            w.ue(
                "num_ref_idx_l0_active_minus1",
                h.num_ref_idx_l0_active_minus1.into(),
            );
            if b {
                w.ue(
                    "num_ref_idx_l1_active_minus1",
                    h.num_ref_idx_l1_active_minus1.into(),
                );
            }
        }
    }
    // ref_pic_list_modification() (7.3.3.1)
    if !i && !si {
        w.f(
            "ref_pic_list_modification_flag_l0",
            h.ref_pic_list_modification_flag_l0,
        );
        if h.ref_pic_list_modification_flag_l0 {
            write_modification(w, &h.ref_pic_list_modification_l0);
        }
    }
    if b {
        w.f(
            "ref_pic_list_modification_flag_l1",
            h.ref_pic_list_modification_flag_l1,
        );
        if h.ref_pic_list_modification_flag_l1 {
            write_modification(w, &h.ref_pic_list_modification_l1);
        }
    }
    // pred_weight_table() (7.3.3.2); ChromaArrayType is 0 with separate_colour_plane_flag.
    if (pps.weighted_pred_flag && (p || sp)) || (pps.weighted_bipred_idc == 1 && b) {
        let t = h
            .pred_weight_table
            .as_ref()
            .expect("the slice has a pred_weight_table()");
        let chroma =
            sps.chroma_format_idc != ChromaFormat::Monochrome && !sps.separate_colour_plane_flag;
        w.ue("luma_log2_weight_denom", t.luma_log2_weight_denom.into());
        if chroma {
            w.ue(
                "chroma_log2_weight_denom",
                t.chroma_log2_weight_denom.into(),
            );
        }
        write_weights(w, 0, h.num_ref_idx_l0_active_minus1, &t.l0, chroma);
        if b {
            write_weights(w, 1, h.num_ref_idx_l1_active_minus1, &t.l1, chroma);
        }
    } else {
        assert!(h.pred_weight_table.is_none());
    }
    // dec_ref_pic_marking() (7.3.3.3)
    if nal_ref_idc != 0 {
        let m = &h.dec_ref_pic_marking;
        if idr {
            w.f(
                "no_output_of_prior_pics_flag",
                m.no_output_of_prior_pics_flag,
            );
            w.f("long_term_reference_flag", m.long_term_reference_flag);
        } else {
            w.f(
                "adaptive_ref_pic_marking_mode_flag",
                m.adaptive_ref_pic_marking_mode_flag,
            );
            if m.adaptive_ref_pic_marking_mode_flag {
                for &(op, diff, value) in &m.mmco_operations {
                    w.ue("memory_management_control_operation", op.into());
                    if op == 1 || op == 3 {
                        w.ue("difference_of_pic_nums_minus1", diff.into());
                    }
                    match op {
                        2 => w.ue("long_term_pic_num", value.into()),
                        3 | 6 => w.ue("long_term_frame_idx", value.into()),
                        4 => w.ue("max_long_term_frame_idx_plus1", value.into()),
                        _ => {}
                    }
                }
                w.ue("memory_management_control_operation", 0);
            }
        }
    }
    if pps.entropy_coding_mode_flag && !i && !si {
        w.ue("cabac_init_idc", h.cabac_init_idc.into());
    }
    w.se("slice_qp_delta", h.slice_qp_delta.into());
    if sp || si {
        if sp {
            w.f("sp_for_switch_flag", h.sp_for_switch_flag);
        }
        w.se("slice_qs_delta", h.slice_qs_delta.into());
    }
    if pps.deblocking_filter_control_present_flag {
        w.ue(
            "disable_deblocking_filter_idc",
            h.disable_deblocking_filter_idc.into(),
        );
        if h.disable_deblocking_filter_idc != 1 {
            w.se(
                "slice_alpha_c0_offset_div2",
                h.slice_alpha_c0_offset_div2.into(),
            );
            w.se("slice_beta_offset_div2", h.slice_beta_offset_div2.into());
        }
    }
    assert_eq!(
        pps.num_slice_groups_minus1, 0,
        "slice_group_change_cycle: no clip has slice groups"
    );
    let end = w.pos();
    if pps.entropy_coding_mode_flag {
        while !w.aligned() {
            w.f("cabac_alignment_one_bit", true);
        }
    }
    end
}

/// An FFmpeg trace fixture written by `scripts/avc_trace_fixture.py`: per traced NAL unit
/// (index in `parse_nal_units` order), its kind and its lines.
pub struct TraceBlock {
    pub nal_index: usize,
    pub kind: String,
    /// The clip stem after the kind (`--label` blocks), else empty.
    pub label: String,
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
                label: parts.get(3).unwrap_or(&"").to_string(),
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
