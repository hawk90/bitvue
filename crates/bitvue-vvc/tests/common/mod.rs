//! Test-side H.266 bit writer and syntax writers (#974, #975).
//!
//! The writers follow FFmpeg's `cbs_h266_syntax_template.c` (the H.266 syntax tables), not
//! `bitvue_vvc`'s parsers, and log every element as FFmpeg's `trace_headers` names it
//! (`bit position`, `name`, `value`), so one writer gives three checks: the log against FFmpeg's
//! trace of a real clip, the written bytes against the clip's RBSP, and parse/write round trips.
#![allow(dead_code)]

use bitvue_vvc::sps::{
    ChromaFormat, GeneralConstraintsInfo, ProfileTierLevel, RefPicListStruct, Sps, GCI_FLAG_NAMES,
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
        assert!(
            n == 64 || v < (1u64 << n),
            "{} = {v} does not fit u({n})",
            name.into()
        );
        let pos = self.pos();
        self.raw(n, v);
        self.log.push((pos, name.into(), v as i64));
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

    pub fn byte_alignment(&mut self) {
        self.f("byte_alignment_bit_equal_to_one", true);
        self.align_zero("byte_alignment_bit_equal_to_zero");
    }

    pub fn trailing_bits(&mut self) {
        self.f("rbsp_stop_one_bit", true);
        self.align_zero("rbsp_alignment_zero_bit");
    }

    pub fn nal_header(&mut self, nal_unit_type: u8, temporal_id_plus1: u8) {
        self.f("forbidden_zero_bit", false);
        self.f("nuh_reserved_zero_bit", false);
        self.u("nuh_layer_id", 6, 0);
        self.u("nal_unit_type", 5, u64::from(nal_unit_type));
        self.u("nuh_temporal_id_plus1", 3, u64::from(temporal_id_plus1));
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

/// Insert emulation prevention bytes (7.4.2) into a NAL unit.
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

fn sub_wh(c: ChromaFormat) -> (u32, u32) {
    match c {
        ChromaFormat::Chroma420 => (2, 2),
        ChromaFormat::Chroma422 => (2, 1),
        _ => (1, 1),
    }
}

/// `profile_tier_level(1, max_sublayers_minus1)`.
pub fn write_ptl(w: &mut W, ptl: &ProfileTierLevel, max_sublayers_minus1: u8) {
    w.u(
        "general_profile_idc",
        7,
        u64::from(ptl.general_profile_idc.idc()),
    );
    w.f("general_tier_flag", ptl.general_tier_flag);
    w.u("general_level_idc", 8, u64::from(ptl.general_level_idc));
    w.f(
        "ptl_frame_only_constraint_flag",
        ptl.ptl_frame_only_constraint_flag,
    );
    w.f(
        "ptl_multilayer_enabled_flag",
        ptl.ptl_multilayer_enabled_flag,
    );
    write_gci(w, &ptl.general_constraints_info);
    let n = usize::from(max_sublayers_minus1);
    for i in (0..n).rev() {
        w.f(
            format!("ptl_sublayer_level_present_flag[{i}]"),
            ptl.ptl_sublayer_level_present_flag[i],
        );
    }
    while !w.aligned() {
        w.f("ptl_reserved_zero_bit", false);
    }
    for i in (0..n).rev() {
        if ptl.ptl_sublayer_level_present_flag[i] {
            w.u(
                format!("sublayer_level_idc[{i}]"),
                8,
                u64::from(ptl.sublayer_level_idc[i]),
            );
        }
    }
    w.u(
        "ptl_num_sub_profiles",
        8,
        u64::from(ptl.ptl_num_sub_profiles),
    );
    for (i, p) in ptl.general_sub_profile_idc.iter().enumerate() {
        w.u(format!("general_sub_profile_idc[{i}]"), 32, u64::from(*p));
    }
}

pub fn write_gci(w: &mut W, g: &GeneralConstraintsInfo) {
    w.f("gci_present_flag", g.gci_present_flag);
    if g.gci_present_flag {
        w.f(
            "gci_intra_only_constraint_flag",
            g.gci_intra_only_constraint_flag,
        );
        w.f(
            "gci_all_layers_independent_constraint_flag",
            g.gci_all_layers_independent_constraint_flag,
        );
        w.f(
            "gci_one_au_only_constraint_flag",
            g.gci_one_au_only_constraint_flag,
        );
        w.u(
            "gci_sixteen_minus_max_bitdepth_constraint_idc",
            4,
            u64::from(g.gci_sixteen_minus_max_bitdepth_constraint_idc),
        );
        w.u(
            "gci_three_minus_max_chroma_format_constraint_idc",
            2,
            u64::from(g.gci_three_minus_max_chroma_format_constraint_idc),
        );
        for i in 0..16 {
            w.f(GCI_FLAG_NAMES[i], g.flags[i]);
        }
        w.u(
            "gci_three_minus_max_log2_ctu_size_constraint_idc",
            2,
            u64::from(g.gci_three_minus_max_log2_ctu_size_constraint_idc),
        );
        for i in 16..60 {
            w.f(GCI_FLAG_NAMES[i], g.flags[i]);
        }
        w.u(
            "gci_num_additional_bits",
            8,
            u64::from(g.gci_num_additional_bits),
        );
        if g.gci_num_additional_bits > 5 {
            for i in 60..66 {
                w.f(GCI_FLAG_NAMES[i], g.flags[i]);
            }
        }
        for i in 0..g.num_reserved_bits {
            w.f(format!("gci_reserved_bit[{i}]"), true);
        }
    }
    w.align_zero("gci_alignment_zero_bit");
}

/// `ref_pic_list_struct(listIdx, rplsIdx)`; `num_in_sps` = `sps_num_ref_pic_lists[listIdx]`.
pub fn write_rpl_struct(
    w: &mut W,
    rpl: &RefPicListStruct,
    rpls_idx: u32,
    num_in_sps: u32,
    sps: &Sps,
) {
    w.ue("num_ref_entries", u64::from(rpl.num_ref_entries));
    if sps.sps_long_term_ref_pics_flag && rpls_idx < num_in_sps && rpl.num_ref_entries > 0 {
        w.f("ltrp_in_header_flag", rpl.ltrp_in_header_flag);
    }
    let weighted = sps.sps_weighted_pred_flag || sps.sps_weighted_bipred_flag;
    let mut j = 0;
    for (i, e) in rpl.entries.iter().enumerate() {
        if sps.sps_inter_layer_prediction_enabled_flag {
            w.f(
                format!("inter_layer_ref_pic_flag[{i}]"),
                e.inter_layer_ref_pic_flag,
            );
        }
        if !e.inter_layer_ref_pic_flag {
            if sps.sps_long_term_ref_pics_flag {
                w.f(format!("st_ref_pic_flag[{i}]"), e.st_ref_pic_flag);
            }
            if e.st_ref_pic_flag {
                w.ue(
                    format!("abs_delta_poc_st[{i}]"),
                    u64::from(e.abs_delta_poc_st),
                );
                let abs = if weighted && i != 0 {
                    e.abs_delta_poc_st
                } else {
                    e.abs_delta_poc_st + 1
                };
                if abs > 0 {
                    w.f(format!("strp_entry_sign_flag[{i}]"), e.strp_entry_sign_flag);
                }
            } else if !rpl.ltrp_in_header_flag {
                w.u(
                    format!("rpls_poc_lsb_lt[{j}]"),
                    u32::from(sps.sps_log2_max_pic_order_cnt_lsb_minus4) + 4,
                    u64::from(e.rpls_poc_lsb_lt.unwrap()),
                );
                j += 1;
            }
        } else {
            w.ue(format!("ilrp_idx[{i}]"), u64::from(e.ilrp_idx.unwrap()));
        }
    }
}

/// `seq_parameter_set_rbsp()` with its NAL unit header (type 15, temporal id plus1 1).
pub fn write_sps(w: &mut W, s: &Sps) {
    w.nal_header(15, 1);
    w.u(
        "sps_seq_parameter_set_id",
        4,
        u64::from(s.sps_seq_parameter_set_id),
    );
    w.u(
        "sps_video_parameter_set_id",
        4,
        u64::from(s.sps_video_parameter_set_id),
    );
    w.u(
        "sps_max_sublayers_minus1",
        3,
        u64::from(s.sps_max_sublayers_minus1),
    );
    w.u(
        "sps_chroma_format_idc",
        2,
        u64::from(s.sps_chroma_format_idc.idc()),
    );
    w.u(
        "sps_log2_ctu_size_minus5",
        2,
        u64::from(s.sps_log2_ctu_size_minus5),
    );
    let ctb_log2 = u32::from(s.sps_log2_ctu_size_minus5) + 5;
    let ctb = 1u32 << ctb_log2;
    let chroma = s.sps_chroma_format_idc != ChromaFormat::Monochrome;
    w.f(
        "sps_ptl_dpb_hrd_params_present_flag",
        s.sps_ptl_dpb_hrd_params_present_flag,
    );
    if s.sps_ptl_dpb_hrd_params_present_flag {
        write_ptl(w, &s.profile_tier_level, s.sps_max_sublayers_minus1);
    }
    w.f("sps_gdr_enabled_flag", s.sps_gdr_enabled_flag);
    w.f(
        "sps_ref_pic_resampling_enabled_flag",
        s.sps_ref_pic_resampling_enabled_flag,
    );
    if s.sps_ref_pic_resampling_enabled_flag {
        w.f(
            "sps_res_change_in_clvs_allowed_flag",
            s.sps_res_change_in_clvs_allowed_flag,
        );
    }
    let width = s.sps_pic_width_max_in_luma_samples;
    let height = s.sps_pic_height_max_in_luma_samples;
    w.ue("sps_pic_width_max_in_luma_samples", u64::from(width));
    w.ue("sps_pic_height_max_in_luma_samples", u64::from(height));
    w.f("sps_conformance_window_flag", s.sps_conformance_window_flag);
    if s.sps_conformance_window_flag {
        w.ue(
            "sps_conf_win_left_offset",
            u64::from(s.sps_conf_win_left_offset),
        );
        w.ue(
            "sps_conf_win_right_offset",
            u64::from(s.sps_conf_win_right_offset),
        );
        w.ue(
            "sps_conf_win_top_offset",
            u64::from(s.sps_conf_win_top_offset),
        );
        w.ue(
            "sps_conf_win_bottom_offset",
            u64::from(s.sps_conf_win_bottom_offset),
        );
    }
    let tmp_w = width.div_ceil(ctb);
    let tmp_h = height.div_ceil(ctb);
    w.f(
        "sps_subpic_info_present_flag",
        s.sps_subpic_info_present_flag,
    );
    if s.sps_subpic_info_present_flag {
        let n = u32::from(s.sps_num_subpics_minus1);
        w.ue("sps_num_subpics_minus1", u64::from(n));
        if n > 0 {
            w.f(
                "sps_independent_subpics_flag",
                s.sps_independent_subpics_flag,
            );
            w.f("sps_subpic_same_size_flag", s.sps_subpic_same_size_flag);
            let wlen = ceil_log2(tmp_w);
            let hlen = ceil_log2(tmp_h);
            for i in 0..=n {
                let sp = s.subpics[i as usize];
                if i == 0 || !s.sps_subpic_same_size_flag {
                    if i > 0 && width > ctb {
                        w.u(
                            format!("sps_subpic_ctu_top_left_x[{i}]"),
                            wlen,
                            u64::from(sp.ctu_top_left_x),
                        );
                    }
                    if i > 0 && height > ctb {
                        w.u(
                            format!("sps_subpic_ctu_top_left_y[{i}]"),
                            hlen,
                            u64::from(sp.ctu_top_left_y),
                        );
                    }
                    if i < n && width > ctb {
                        w.u(
                            format!("sps_subpic_width_minus1[{i}]"),
                            wlen,
                            u64::from(sp.width_minus1),
                        );
                    }
                    if i < n && height > ctb {
                        w.u(
                            format!("sps_subpic_height_minus1[{i}]"),
                            hlen,
                            u64::from(sp.height_minus1),
                        );
                    }
                }
                if !s.sps_independent_subpics_flag {
                    w.f(
                        format!("sps_subpic_treated_as_pic_flag[{i}]"),
                        sp.treated_as_pic_flag,
                    );
                    w.f(
                        format!("sps_loop_filter_across_subpic_enabled_flag[{i}]"),
                        sp.loop_filter_across_subpic_enabled_flag,
                    );
                }
            }
        }
        w.ue(
            "sps_subpic_id_len_minus1",
            u64::from(s.sps_subpic_id_len_minus1),
        );
        w.f(
            "sps_subpic_id_mapping_explicitly_signalled_flag",
            s.sps_subpic_id_mapping_explicitly_signalled_flag,
        );
        if s.sps_subpic_id_mapping_explicitly_signalled_flag {
            w.f(
                "sps_subpic_id_mapping_present_flag",
                s.sps_subpic_id_mapping_present_flag,
            );
            if s.sps_subpic_id_mapping_present_flag {
                for (i, id) in s.sps_subpic_id.iter().enumerate() {
                    w.u(
                        format!("sps_subpic_id[{i}]"),
                        u32::from(s.sps_subpic_id_len_minus1) + 1,
                        u64::from(*id),
                    );
                }
            }
        }
    }
    w.ue("sps_bitdepth_minus8", u64::from(s.sps_bitdepth_minus8));
    w.f(
        "sps_entropy_coding_sync_enabled_flag",
        s.sps_entropy_coding_sync_enabled_flag,
    );
    w.f(
        "sps_entry_point_offsets_present_flag",
        s.sps_entry_point_offsets_present_flag,
    );
    w.u(
        "sps_log2_max_pic_order_cnt_lsb_minus4",
        4,
        u64::from(s.sps_log2_max_pic_order_cnt_lsb_minus4),
    );
    w.f("sps_poc_msb_cycle_flag", s.sps_poc_msb_cycle_flag);
    if s.sps_poc_msb_cycle_flag {
        w.ue(
            "sps_poc_msb_cycle_len_minus1",
            u64::from(s.sps_poc_msb_cycle_len_minus1),
        );
    }
    w.u(
        "sps_num_extra_ph_bytes",
        2,
        u64::from(s.sps_num_extra_ph_bytes),
    );
    for (i, b) in s.sps_extra_ph_bit_present_flag.iter().enumerate() {
        w.f(format!("sps_extra_ph_bit_present_flag[{i}]"), *b);
    }
    w.u(
        "sps_num_extra_sh_bytes",
        2,
        u64::from(s.sps_num_extra_sh_bytes),
    );
    for (i, b) in s.sps_extra_sh_bit_present_flag.iter().enumerate() {
        w.f(format!("sps_extra_sh_bit_present_flag[{i}]"), *b);
    }
    if s.sps_ptl_dpb_hrd_params_present_flag {
        if s.sps_max_sublayers_minus1 > 0 {
            w.f(
                "sps_sublayer_dpb_params_flag",
                s.sps_sublayer_dpb_params_flag,
            );
        }
        let first = if s.sps_sublayer_dpb_params_flag {
            0
        } else {
            s.sps_max_sublayers_minus1
        };
        for i in first..=s.sps_max_sublayers_minus1 {
            let d = s.dpb_parameters[usize::from(i)];
            w.ue(
                format!("dpb_max_dec_pic_buffering_minus1[{i}]"),
                u64::from(d.dpb_max_dec_pic_buffering_minus1),
            );
            w.ue(
                format!("dpb_max_num_reorder_pics[{i}]"),
                u64::from(d.dpb_max_num_reorder_pics),
            );
            w.ue(
                format!("dpb_max_latency_increase_plus1[{i}]"),
                u64::from(d.dpb_max_latency_increase_plus1),
            );
        }
    }
    let p = &s.partition;
    let dt = &s.dual_tree;
    w.ue(
        "sps_log2_min_luma_coding_block_size_minus2",
        u64::from(s.sps_log2_min_luma_coding_block_size_minus2),
    );
    w.f(
        "sps_partition_constraints_override_enabled_flag",
        p.sps_partition_constraints_override_enabled_flag,
    );
    w.ue(
        "sps_log2_diff_min_qt_min_cb_intra_slice_luma",
        u64::from(p.sps_log2_diff_min_qt_min_cb_intra_slice_luma),
    );
    w.ue(
        "sps_max_mtt_hierarchy_depth_intra_slice_luma",
        u64::from(dt.max_mtt_hierarchy_depth_intra_slice_luma),
    );
    if dt.max_mtt_hierarchy_depth_intra_slice_luma != 0 {
        w.ue(
            "sps_log2_diff_max_bt_min_qt_intra_slice_luma",
            u64::from(p.sps_log2_diff_max_bt_min_qt_intra_slice_luma),
        );
        w.ue(
            "sps_log2_diff_max_tt_min_qt_intra_slice_luma",
            u64::from(p.sps_log2_diff_max_tt_min_qt_intra_slice_luma),
        );
    }
    if chroma {
        w.f(
            "sps_qtbtt_dual_tree_intra_flag",
            dt.qtbtt_dual_tree_intra_flag,
        );
    }
    if dt.qtbtt_dual_tree_intra_flag {
        w.ue(
            "sps_log2_diff_min_qt_min_cb_intra_slice_chroma",
            u64::from(p.sps_log2_diff_min_qt_min_cb_intra_slice_chroma),
        );
        w.ue(
            "sps_max_mtt_hierarchy_depth_intra_slice_chroma",
            u64::from(dt.max_mtt_hierarchy_depth_intra_slice_chroma),
        );
        if dt.max_mtt_hierarchy_depth_intra_slice_chroma != 0 {
            w.ue(
                "sps_log2_diff_max_bt_min_qt_intra_slice_chroma",
                u64::from(p.sps_log2_diff_max_bt_min_qt_intra_slice_chroma),
            );
            w.ue(
                "sps_log2_diff_max_tt_min_qt_intra_slice_chroma",
                u64::from(p.sps_log2_diff_max_tt_min_qt_intra_slice_chroma),
            );
        }
    }
    w.ue(
        "sps_log2_diff_min_qt_min_cb_inter_slice",
        u64::from(p.sps_log2_diff_min_qt_min_cb_inter_slice),
    );
    w.ue(
        "sps_max_mtt_hierarchy_depth_inter_slice",
        u64::from(dt.max_mtt_hierarchy_depth_inter_slice),
    );
    if dt.max_mtt_hierarchy_depth_inter_slice != 0 {
        w.ue(
            "sps_log2_diff_max_bt_min_qt_inter_slice",
            u64::from(p.sps_log2_diff_max_bt_min_qt_inter_slice),
        );
        w.ue(
            "sps_log2_diff_max_tt_min_qt_inter_slice",
            u64::from(p.sps_log2_diff_max_tt_min_qt_inter_slice),
        );
    }
    if ctb > 32 {
        w.f(
            "sps_max_luma_transform_size_64_flag",
            s.sps_max_luma_transform_size_64_flag,
        );
    }
    w.f(
        "sps_transform_skip_enabled_flag",
        s.sps_transform_skip_enabled_flag,
    );
    if s.sps_transform_skip_enabled_flag {
        w.ue(
            "sps_log2_transform_skip_max_size_minus2",
            u64::from(s.sps_log2_transform_skip_max_size_minus2),
        );
        w.f("sps_bdpcm_enabled_flag", s.sps_bdpcm_enabled_flag);
    }
    w.f("sps_mts_enabled_flag", s.sps_mts_enabled_flag);
    if s.sps_mts_enabled_flag {
        w.f(
            "sps_explicit_mts_intra_enabled_flag",
            s.sps_explicit_mts_intra_enabled_flag,
        );
        w.f(
            "sps_explicit_mts_inter_enabled_flag",
            s.sps_explicit_mts_inter_enabled_flag,
        );
    }
    w.f("sps_lfnst_enabled_flag", s.sps_lfnst_enabled_flag);
    if chroma {
        w.f("sps_joint_cbcr_enabled_flag", s.sps_joint_cbcr_enabled_flag);
        w.f(
            "sps_same_qp_table_for_chroma_flag",
            s.sps_same_qp_table_for_chroma_flag,
        );
        for (i, t) in s.chroma_qp_tables.iter().enumerate() {
            w.se(
                format!("sps_qp_table_start_minus26[{i}]"),
                i64::from(t.qp_table_start_minus26),
            );
            w.ue(
                format!("sps_num_points_in_qp_table_minus1[{i}]"),
                u64::from(t.num_points_in_qp_table_minus1),
            );
            for j in 0..t.delta_qp_in_val_minus1.len() {
                w.ue(
                    format!("sps_delta_qp_in_val_minus1[{i}][{j}]"),
                    u64::from(t.delta_qp_in_val_minus1[j]),
                );
                w.ue(
                    format!("sps_delta_qp_diff_val[{i}][{j}]"),
                    u64::from(t.delta_qp_diff_val[j]),
                );
            }
        }
    }
    w.f("sps_sao_enabled_flag", s.sps_sao_enabled_flag);
    w.f("sps_alf_enabled_flag", s.alf.alf_enabled_flag);
    if s.alf.alf_enabled_flag && chroma {
        w.f("sps_ccalf_enabled_flag", s.alf.ccalf_enabled_flag);
    }
    w.f("sps_lmcs_enabled_flag", s.lmcs.lmcs_enabled_flag);
    w.f("sps_weighted_pred_flag", s.sps_weighted_pred_flag);
    w.f("sps_weighted_bipred_flag", s.sps_weighted_bipred_flag);
    w.f("sps_long_term_ref_pics_flag", s.sps_long_term_ref_pics_flag);
    if s.sps_video_parameter_set_id > 0 {
        w.f(
            "sps_inter_layer_prediction_enabled_flag",
            s.sps_inter_layer_prediction_enabled_flag,
        );
    }
    w.f("sps_idr_rpl_present_flag", s.sps_idr_rpl_present_flag);
    w.f("sps_rpl1_same_as_rpl0_flag", s.sps_rpl1_same_as_rpl0_flag);
    let lists = if s.sps_rpl1_same_as_rpl0_flag { 1 } else { 2 };
    for i in 0..lists {
        let n = u32::from(s.sps_num_ref_pic_lists[i]);
        w.ue(format!("sps_num_ref_pic_lists[{i}]"), u64::from(n));
        for (j, rpl) in s.ref_pic_list_structs[i].iter().enumerate() {
            write_rpl_struct(w, rpl, j as u32, n, s);
        }
    }
    w.f(
        "sps_ref_wraparound_enabled_flag",
        s.sps_ref_wraparound_enabled_flag,
    );
    w.f(
        "sps_temporal_mvp_enabled_flag",
        s.sps_temporal_mvp_enabled_flag,
    );
    if s.sps_temporal_mvp_enabled_flag {
        w.f("sps_sbtmvp_enabled_flag", s.sps_sbtmvp_enabled_flag);
    }
    w.f("sps_amvr_enabled_flag", s.sps_amvr_enabled_flag);
    w.f("sps_bdof_enabled_flag", s.sps_bdof_enabled_flag);
    if s.sps_bdof_enabled_flag {
        w.f(
            "sps_bdof_control_present_in_ph_flag",
            s.sps_bdof_control_present_in_ph_flag,
        );
    }
    w.f("sps_smvd_enabled_flag", s.sps_smvd_enabled_flag);
    w.f("sps_dmvr_enabled_flag", s.sps_dmvr_enabled_flag);
    if s.sps_dmvr_enabled_flag {
        w.f(
            "sps_dmvr_control_present_in_ph_flag",
            s.sps_dmvr_control_present_in_ph_flag,
        );
    }
    w.f("sps_mmvd_enabled_flag", s.sps_mmvd_enabled_flag);
    if s.sps_mmvd_enabled_flag {
        w.f(
            "sps_mmvd_fullpel_only_enabled_flag",
            s.sps_mmvd_fullpel_only_enabled_flag,
        );
    }
    w.ue(
        "sps_six_minus_max_num_merge_cand",
        u64::from(s.sps_six_minus_max_num_merge_cand),
    );
    let max_merge = 6 - u32::from(s.sps_six_minus_max_num_merge_cand);
    w.f("sps_sbt_enabled_flag", s.sps_sbt_enabled_flag);
    w.f("sps_affine_enabled_flag", s.sps_affine_enabled_flag);
    if s.sps_affine_enabled_flag {
        w.ue(
            "sps_five_minus_max_num_subblock_merge_cand",
            u64::from(s.sps_five_minus_max_num_subblock_merge_cand),
        );
        w.f(
            "sps_6param_affine_enabled_flag",
            s.sps_6param_affine_enabled_flag,
        );
        if s.sps_amvr_enabled_flag {
            w.f(
                "sps_affine_amvr_enabled_flag",
                s.sps_affine_amvr_enabled_flag,
            );
        }
        w.f(
            "sps_affine_prof_enabled_flag",
            s.sps_affine_prof_enabled_flag,
        );
        if s.sps_affine_prof_enabled_flag {
            w.f(
                "sps_prof_control_present_in_ph_flag",
                s.sps_prof_control_present_in_ph_flag,
            );
        }
    }
    w.f("sps_bcw_enabled_flag", s.sps_bcw_enabled_flag);
    w.f("sps_ciip_enabled_flag", s.sps_ciip_enabled_flag);
    if max_merge >= 2 {
        w.f("sps_gpm_enabled_flag", s.sps_gpm_enabled_flag);
        if s.sps_gpm_enabled_flag && max_merge >= 3 {
            w.ue(
                "sps_max_num_merge_cand_minus_max_num_gpm_cand",
                u64::from(s.sps_max_num_merge_cand_minus_max_num_gpm_cand),
            );
        }
    }
    w.ue(
        "sps_log2_parallel_merge_level_minus2",
        u64::from(s.sps_log2_parallel_merge_level_minus2),
    );
    w.f("sps_isp_enabled_flag", s.sps_isp_enabled_flag);
    w.f("sps_mrl_enabled_flag", s.sps_mrl_enabled_flag);
    w.f("sps_mip_enabled_flag", s.sps_mip_enabled_flag);
    if chroma {
        w.f("sps_cclm_enabled_flag", s.sps_cclm_enabled_flag);
    }
    if s.sps_chroma_format_idc == ChromaFormat::Chroma420 {
        w.f(
            "sps_chroma_horizontal_collocated_flag",
            s.sps_chroma_horizontal_collocated_flag,
        );
        w.f(
            "sps_chroma_vertical_collocated_flag",
            s.sps_chroma_vertical_collocated_flag,
        );
    }
    w.f("sps_palette_enabled_flag", s.sps_palette_enabled_flag);
    if s.sps_chroma_format_idc == ChromaFormat::Chroma444 && !s.sps_max_luma_transform_size_64_flag
    {
        w.f("sps_act_enabled_flag", s.sps_act_enabled_flag);
    }
    if s.sps_transform_skip_enabled_flag || s.sps_palette_enabled_flag {
        w.ue("sps_min_qp_prime_ts", u64::from(s.sps_min_qp_prime_ts));
    }
    w.f("sps_ibc_enabled_flag", s.sps_ibc_enabled_flag);
    if s.sps_ibc_enabled_flag {
        w.ue(
            "sps_six_minus_max_num_ibc_merge_cand",
            u64::from(s.sps_six_minus_max_num_ibc_merge_cand),
        );
    }
    w.f("sps_ladf_enabled_flag", s.sps_ladf_enabled_flag);
    if let Some(l) = &s.ladf {
        w.u(
            "sps_num_ladf_intervals_minus2",
            2,
            u64::from(l.sps_num_ladf_intervals_minus2),
        );
        w.se(
            "sps_ladf_lowest_interval_qp_offset",
            i64::from(l.sps_ladf_lowest_interval_qp_offset),
        );
        for i in 0..l.sps_ladf_qp_offset.len() {
            w.se(
                format!("sps_ladf_qp_offset[{i}]"),
                i64::from(l.sps_ladf_qp_offset[i]),
            );
            w.ue(
                format!("sps_ladf_delta_threshold_minus1[{i}]"),
                u64::from(l.sps_ladf_delta_threshold_minus1[i]),
            );
        }
    }
    w.f(
        "sps_explicit_scaling_list_enabled_flag",
        s.sps_explicit_scaling_list_enabled_flag,
    );
    if s.sps_lfnst_enabled_flag && s.sps_explicit_scaling_list_enabled_flag {
        w.f(
            "sps_scaling_matrix_for_lfnst_disabled_flag",
            s.sps_scaling_matrix_for_lfnst_disabled_flag,
        );
    }
    if s.sps_act_enabled_flag && s.sps_explicit_scaling_list_enabled_flag {
        w.f(
            "sps_scaling_matrix_for_alternative_colour_space_disabled_flag",
            s.sps_scaling_matrix_for_alternative_colour_space_disabled_flag,
        );
    }
    if s.sps_scaling_matrix_for_alternative_colour_space_disabled_flag {
        w.f(
            "sps_scaling_matrix_designated_colour_space_flag",
            s.sps_scaling_matrix_designated_colour_space_flag,
        );
    }
    w.f("sps_dep_quant_enabled_flag", s.sps_dep_quant_enabled_flag);
    w.f(
        "sps_sign_data_hiding_enabled_flag",
        s.sps_sign_data_hiding_enabled_flag,
    );
    w.f(
        "sps_virtual_boundaries_enabled_flag",
        s.sps_virtual_boundaries_enabled_flag,
    );
    if s.sps_virtual_boundaries_enabled_flag {
        w.f(
            "sps_virtual_boundaries_present_flag",
            s.sps_virtual_boundaries_present_flag,
        );
        if s.sps_virtual_boundaries_present_flag {
            w.ue(
                "sps_num_ver_virtual_boundaries",
                s.sps_virtual_boundary_pos_x_minus1.len() as u64,
            );
            for (i, x) in s.sps_virtual_boundary_pos_x_minus1.iter().enumerate() {
                w.ue(
                    format!("sps_virtual_boundary_pos_x_minus1[{i}]"),
                    u64::from(*x),
                );
            }
            w.ue(
                "sps_num_hor_virtual_boundaries",
                s.sps_virtual_boundary_pos_y_minus1.len() as u64,
            );
            for (i, y) in s.sps_virtual_boundary_pos_y_minus1.iter().enumerate() {
                w.ue(
                    format!("sps_virtual_boundary_pos_y_minus1[{i}]"),
                    u64::from(*y),
                );
            }
        }
    }
    if s.sps_ptl_dpb_hrd_params_present_flag {
        w.f(
            "sps_timing_hrd_params_present_flag",
            s.sps_timing_hrd_params_present_flag,
        );
        if let Some(g) = &s.general_timing_hrd_parameters {
            w.u("num_units_in_tick", 32, u64::from(g.num_units_in_tick));
            w.u("time_scale", 32, u64::from(g.time_scale));
            w.f(
                "general_nal_hrd_params_present_flag",
                g.general_nal_hrd_params_present_flag,
            );
            w.f(
                "general_vcl_hrd_params_present_flag",
                g.general_vcl_hrd_params_present_flag,
            );
            if g.general_nal_hrd_params_present_flag || g.general_vcl_hrd_params_present_flag {
                w.f(
                    "general_same_pic_timing_in_all_ols_flag",
                    g.general_same_pic_timing_in_all_ols_flag,
                );
                w.f(
                    "general_du_hrd_params_present_flag",
                    g.general_du_hrd_params_present_flag,
                );
                if g.general_du_hrd_params_present_flag {
                    w.u("tick_divisor_minus2", 8, u64::from(g.tick_divisor_minus2));
                }
                w.u("bit_rate_scale", 4, u64::from(g.bit_rate_scale));
                w.u("cpb_size_scale", 4, u64::from(g.cpb_size_scale));
                if g.general_du_hrd_params_present_flag {
                    w.u("cpb_size_du_scale", 4, u64::from(g.cpb_size_du_scale));
                }
                w.ue("hrd_cpb_cnt_minus1", u64::from(g.hrd_cpb_cnt_minus1));
            }
            if s.sps_max_sublayers_minus1 > 0 {
                w.f(
                    "sps_sublayer_cpb_params_present_flag",
                    s.sps_sublayer_cpb_params_present_flag,
                );
            }
            for o in &s.ols_timing_hrd_parameters {
                let i = o.sublayer;
                w.f(
                    format!("fixed_pic_rate_general_flag[{i}]"),
                    o.fixed_pic_rate_general_flag,
                );
                if !o.fixed_pic_rate_general_flag {
                    w.f(
                        format!("fixed_pic_rate_within_cvs_flag[{i}]"),
                        o.fixed_pic_rate_within_cvs_flag,
                    );
                }
                if o.fixed_pic_rate_within_cvs_flag {
                    w.ue(
                        format!("elemental_duration_in_tc_minus1[{i}]"),
                        u64::from(o.elemental_duration_in_tc_minus1),
                    );
                } else if (g.general_nal_hrd_params_present_flag
                    || g.general_vcl_hrd_params_present_flag)
                    && g.hrd_cpb_cnt_minus1 == 0
                {
                    w.f(format!("low_delay_hrd_flag[{i}]"), o.low_delay_hrd_flag);
                }
                for cpbs in [&o.nal, &o.vcl] {
                    for (j, c) in cpbs.iter().enumerate() {
                        w.ue(
                            format!("bit_rate_value_minus1[{i}][{j}]"),
                            u64::from(c.bit_rate_value_minus1),
                        );
                        w.ue(
                            format!("cpb_size_value_minus1[{i}][{j}]"),
                            u64::from(c.cpb_size_value_minus1),
                        );
                        if g.general_du_hrd_params_present_flag {
                            w.ue(
                                format!("cpb_size_du_value_minus1[{i}][{j}]"),
                                u64::from(c.cpb_size_du_value_minus1),
                            );
                            w.ue(
                                format!("bit_rate_du_value_minus1[{i}][{j}]"),
                                u64::from(c.bit_rate_du_value_minus1),
                            );
                        }
                        w.f(format!("cbr_flag[{i}][{j}]"), c.cbr_flag);
                    }
                }
            }
        }
    }
    w.f("sps_field_seq_flag", s.sps_field_seq_flag);
    w.f(
        "sps_vui_parameters_present_flag",
        s.sps_vui_parameters_present_flag,
    );
    if s.sps_vui_parameters_present_flag {
        w.ue(
            "sps_vui_payload_size_minus1",
            u64::from(s.sps_vui_payload_size_minus1),
        );
        w.align_zero("sps_vui_alignment_zero_bit");
        let start = w.pos();
        let v = &s.vui;
        w.f("vui_progressive_source_flag", v.vui_progressive_source_flag);
        w.f("vui_interlaced_source_flag", v.vui_interlaced_source_flag);
        w.f(
            "vui_non_packed_constraint_flag",
            v.vui_non_packed_constraint_flag,
        );
        w.f(
            "vui_non_projected_constraint_flag",
            v.vui_non_projected_constraint_flag,
        );
        w.f(
            "vui_aspect_ratio_info_present_flag",
            v.vui_aspect_ratio_info_present_flag,
        );
        if v.vui_aspect_ratio_info_present_flag {
            w.f(
                "vui_aspect_ratio_constant_flag",
                v.vui_aspect_ratio_constant_flag,
            );
            w.u("vui_aspect_ratio_idc", 8, u64::from(v.vui_aspect_ratio_idc));
            if v.vui_aspect_ratio_idc == 255 {
                w.u("vui_sar_width", 16, u64::from(v.vui_sar_width));
                w.u("vui_sar_height", 16, u64::from(v.vui_sar_height));
            }
        }
        w.f(
            "vui_overscan_info_present_flag",
            v.vui_overscan_info_present_flag,
        );
        if v.vui_overscan_info_present_flag {
            w.f(
                "vui_overscan_appropriate_flag",
                v.vui_overscan_appropriate_flag,
            );
        }
        w.f(
            "vui_colour_description_present_flag",
            v.vui_colour_description_present_flag,
        );
        if v.vui_colour_description_present_flag {
            w.u("vui_colour_primaries", 8, u64::from(v.vui_colour_primaries));
            w.u(
                "vui_transfer_characteristics",
                8,
                u64::from(v.vui_transfer_characteristics),
            );
            w.u("vui_matrix_coeffs", 8, u64::from(v.vui_matrix_coeffs));
            w.f("vui_full_range_flag", v.vui_full_range_flag);
        }
        w.f(
            "vui_chroma_loc_info_present_flag",
            v.vui_chroma_loc_info_present_flag,
        );
        if v.vui_chroma_loc_info_present_flag {
            if v.vui_progressive_source_flag && !v.vui_interlaced_source_flag {
                w.ue(
                    "vui_chroma_sample_loc_type_frame",
                    u64::from(v.vui_chroma_sample_loc_type_frame),
                );
            } else {
                w.ue(
                    "vui_chroma_sample_loc_type_top_field",
                    u64::from(v.vui_chroma_sample_loc_type_top_field),
                );
                w.ue(
                    "vui_chroma_sample_loc_type_bottom_field",
                    u64::from(v.vui_chroma_sample_loc_type_bottom_field),
                );
            }
        }
        let end = start + 8 * (u64::from(s.sps_vui_payload_size_minus1) + 1);
        if w.pos() < end {
            w.f("vui_payload_bit_equal_to_one", true);
            w.align_zero("vui_payload_bit_equal_to_zero");
            while w.pos() < end {
                w.raw(8, 0);
            }
        }
    }
    w.f("sps_extension_flag", s.sps_extension_flag);
    if s.sps_extension_flag {
        w.f("sps_range_extension_flag", s.sps_range_extension_flag);
        w.u("sps_extension_7bits", 7, u64::from(s.sps_extension_7bits));
        if s.sps_range_extension_flag {
            w.f("sps_extended_precision_flag", s.sps_extended_precision_flag);
            if s.sps_transform_skip_enabled_flag {
                w.f(
                    "sps_ts_residual_coding_rice_present_in_sh_flag",
                    s.sps_ts_residual_coding_rice_present_in_sh_flag,
                );
            }
            w.f("sps_rrc_rice_extension_flag", s.sps_rrc_rice_extension_flag);
            w.f(
                "sps_persistent_rice_adaptation_enabled_flag",
                s.sps_persistent_rice_adaptation_enabled_flag,
            );
            w.f(
                "sps_reverse_last_sig_coeff_enabled_flag",
                s.sps_reverse_last_sig_coeff_enabled_flag,
            );
        }
    }
    w.trailing_bits();
}

/// An FFmpeg trace fixture written by `scripts/vvc_trace_fixture.py`: per traced NAL unit
/// (index in `parse_nal_units` order), its kind and its lines.
pub struct TraceBlock {
    pub nal_index: usize,
    pub kind: String,
    /// The clip stem after the kind (`--sps-only` blocks), else empty.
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

/// A small valid SPS in the shape vvenc writes (4:2:0 10-bit, 64x64, CTU 64, PTL/DPB present,
/// one short-term RPL per list), with the inferred fields the parser fills in.
pub fn base_sps() -> Sps {
    use bitvue_vvc::sps::{ChromaQpTable, DpbParameters, Profile, RefPicListEntry, SubpicLayout};
    let mut s = Sps {
        sps_log2_ctu_size_minus5: 1,
        sps_ptl_dpb_hrd_params_present_flag: true,
        sps_pic_width_max_in_luma_samples: 64,
        sps_pic_height_max_in_luma_samples: 64,
        sps_bitdepth_minus8: 2,
        sps_entry_point_offsets_present_flag: true,
        sps_log2_max_pic_order_cnt_lsb_minus4: 4,
        dpb_parameters: vec![DpbParameters {
            dpb_max_dec_pic_buffering_minus1: 4,
            dpb_max_num_reorder_pics: 0,
            dpb_max_latency_increase_plus1: 0,
        }],
        sps_same_qp_table_for_chroma_flag: true,
        chroma_qp_tables: vec![ChromaQpTable {
            qp_table_start_minus26: -9,
            num_points_in_qp_table_minus1: 0,
            delta_qp_in_val_minus1: vec![4],
            delta_qp_diff_val: vec![2],
        }],
        sps_num_ref_pic_lists: [1, 1],
        sps_rpl1_same_as_rpl0_flag: true,
        sps_six_minus_max_num_merge_cand: 1,
        ..Sps::default()
    };
    s.profile_tier_level.general_profile_idc = Profile::Main10;
    s.profile_tier_level.general_level_idc = 16;
    s.profile_tier_level.sublayer_level_idc = vec![16];
    let rpl = RefPicListStruct {
        num_ref_entries: 1,
        ltrp_in_header_flag: false,
        entries: vec![RefPicListEntry {
            st_ref_pic_flag: true,
            abs_delta_poc_st: 0,
            strp_entry_sign_flag: false,
            ..RefPicListEntry::default()
        }],
    };
    s.ref_pic_list_structs = [vec![rpl.clone()], vec![rpl]];
    s.subpics = vec![SubpicLayout {
        width_minus1: 0,
        height_minus1: 0,
        treated_as_pic_flag: true,
        ..SubpicLayout::default()
    }];
    s
}

/// Encode an SPS and return (NAL unit bytes with header, RBSP payload after the header).
pub fn sps_bytes(s: &Sps) -> (Vec<u8>, Vec<u8>) {
    let mut w = W::new();
    write_sps(&mut w, s);
    let bytes = w.bytes();
    let payload = bytes[2..].to_vec();
    (bytes, payload)
}

pub mod hl;
