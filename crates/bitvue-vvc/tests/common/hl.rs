//! Test-side writers of the PPS, picture header and slice header (#975), after FFmpeg's
//! `cbs_h266_syntax_template.c` like the SPS writer, with FFmpeg's `trace_headers` names.
//!
//! The writers take the parsed structures (`bitvue_vvc`'s) as the values to write, but derive
//! every syntax condition themselves (tile counts, which slice fields are present), so a
//! wrong derivation in the parser shows up as a different trace or different bits.

// The writers index syntax arrays the way the syntax tables do.
#![allow(clippy::needless_range_loop)]

use super::{ceil_log2, write_rpl_struct, W};
use bitvue_vvc::pps::Pps;
use bitvue_vvc::slice::{
    AlfParams, DeblockingParams, PictureHeader, PredWeightTable, RefPicLists, SliceHeader,
    SliceType,
};
use bitvue_vvc::sps::{ChromaFormat, Sps};

/// 6.5.1 column widths / row heights from the explicit sizes.
pub fn tile_sizes(minus1: &[u32], total: u32) -> Vec<u32> {
    let mut out: Vec<u32> = minus1.iter().map(|w| w + 1).collect();
    // Saturating: the writer also writes sizes past the picture (error tests).
    let mut remaining = total.saturating_sub(out.iter().sum::<u32>());
    let uniform = *out.last().unwrap();
    while remaining >= uniform {
        out.push(uniform);
        remaining -= uniform;
    }
    if remaining > 0 {
        out.push(remaining);
    }
    out
}

/// `pic_parameter_set_rbsp()` with its NAL unit header (type 16).
pub fn write_pps(w: &mut W, p: &Pps) {
    w.nal_header(16, 1);
    w.u(
        "pps_pic_parameter_set_id",
        6,
        p.pps_pic_parameter_set_id.into(),
    );
    w.u(
        "pps_seq_parameter_set_id",
        4,
        p.pps_seq_parameter_set_id.into(),
    );
    w.f(
        "pps_mixed_nalu_types_in_pic_flag",
        p.pps_mixed_nalu_types_in_pic_flag,
    );
    w.ue(
        "pps_pic_width_in_luma_samples",
        p.pps_pic_width_in_luma_samples.into(),
    );
    w.ue(
        "pps_pic_height_in_luma_samples",
        p.pps_pic_height_in_luma_samples.into(),
    );
    w.f("pps_conformance_window_flag", p.pps_conformance_window_flag);
    if p.pps_conformance_window_flag {
        w.ue(
            "pps_conf_win_left_offset",
            p.pps_conf_win_left_offset.into(),
        );
        w.ue(
            "pps_conf_win_right_offset",
            p.pps_conf_win_right_offset.into(),
        );
        w.ue("pps_conf_win_top_offset", p.pps_conf_win_top_offset.into());
        w.ue(
            "pps_conf_win_bottom_offset",
            p.pps_conf_win_bottom_offset.into(),
        );
    }
    w.f(
        "pps_scaling_window_explicit_signalling_flag",
        p.pps_scaling_window_explicit_signalling_flag,
    );
    if p.pps_scaling_window_explicit_signalling_flag {
        w.se(
            "pps_scaling_win_left_offset",
            p.pps_scaling_win_left_offset.into(),
        );
        w.se(
            "pps_scaling_win_right_offset",
            p.pps_scaling_win_right_offset.into(),
        );
        w.se(
            "pps_scaling_win_top_offset",
            p.pps_scaling_win_top_offset.into(),
        );
        w.se(
            "pps_scaling_win_bottom_offset",
            p.pps_scaling_win_bottom_offset.into(),
        );
    }
    w.f(
        "pps_output_flag_present_flag",
        p.pps_output_flag_present_flag,
    );
    w.f("pps_no_pic_partition_flag", p.pps_no_pic_partition_flag);
    w.f(
        "pps_subpic_id_mapping_present_flag",
        p.pps_subpic_id_mapping_present_flag,
    );
    if p.pps_subpic_id_mapping_present_flag {
        if !p.pps_no_pic_partition_flag {
            w.ue("pps_num_subpics_minus1", p.pps_num_subpics_minus1.into());
        }
        w.ue(
            "pps_subpic_id_len_minus1",
            p.pps_subpic_id_len_minus1.into(),
        );
        for (i, id) in p.pps_subpic_id.iter().enumerate() {
            w.u(
                format!("pps_subpic_id[{i}]"),
                u32::from(p.pps_subpic_id_len_minus1) + 1,
                (*id).into(),
            );
        }
    }
    if !p.pps_no_pic_partition_flag {
        let l = p.pps_log2_ctu_size_minus5.unwrap();
        w.u("pps_log2_ctu_size_minus5", 2, l.into());
        let ctb = 1u32 << (l + 5);
        let pw = p.pps_pic_width_in_luma_samples.div_ceil(ctb);
        let ph = p.pps_pic_height_in_luma_samples.div_ceil(ctb);
        w.ue(
            "pps_num_exp_tile_columns_minus1",
            p.pps_num_exp_tile_columns_minus1.into(),
        );
        w.ue(
            "pps_num_exp_tile_rows_minus1",
            p.pps_num_exp_tile_rows_minus1.into(),
        );
        for (i, v) in p.pps_tile_column_width_minus1.iter().enumerate() {
            w.ue(format!("pps_tile_column_width_minus1[{i}]"), (*v).into());
        }
        for (i, v) in p.pps_tile_row_height_minus1.iter().enumerate() {
            w.ue(format!("pps_tile_row_height_minus1[{i}]"), (*v).into());
        }
        let cols = tile_sizes(&p.pps_tile_column_width_minus1, pw);
        let rows = tile_sizes(&p.pps_tile_row_height_minus1, ph);
        let (nc, nr) = (cols.len() as u32, rows.len() as u32);
        if nc * nr > 1 {
            w.f(
                "pps_loop_filter_across_tiles_enabled_flag",
                p.pps_loop_filter_across_tiles_enabled_flag,
            );
            w.f("pps_rect_slice_flag", p.pps_rect_slice_flag);
        }
        if p.pps_rect_slice_flag {
            w.f(
                "pps_single_slice_per_subpic_flag",
                p.pps_single_slice_per_subpic_flag,
            );
        }
        if p.pps_rect_slice_flag && !p.pps_single_slice_per_subpic_flag {
            let n = p.pps_num_slices_in_pic_minus1 as usize;
            w.ue("pps_num_slices_in_pic_minus1", n as u64);
            if n > 1 {
                w.f(
                    "pps_tile_idx_delta_present_flag",
                    p.pps_tile_idx_delta_present_flag,
                );
            }
            let mut tile_idx = 0u32;
            let mut i = 0;
            while i < n {
                let (tx, ty) = (tile_idx % nc, tile_idx / nc);
                if tx != nc - 1 {
                    w.ue(
                        format!("pps_slice_width_in_tiles_minus1[{i}]"),
                        p.pps_slice_width_in_tiles_minus1[i].into(),
                    );
                }
                if ty != nr - 1 && (p.pps_tile_idx_delta_present_flag || tx == 0) {
                    w.ue(
                        format!("pps_slice_height_in_tiles_minus1[{i}]"),
                        p.pps_slice_height_in_tiles_minus1[i].into(),
                    );
                }
                if p.pps_slice_width_in_tiles_minus1[i] == 0
                    && p.pps_slice_height_in_tiles_minus1[i] == 0
                    && rows[ty as usize] > 1
                {
                    let num_exp = p.pps_num_exp_slices_in_tile[i];
                    w.ue(format!("pps_num_exp_slices_in_tile[{i}]"), num_exp.into());
                    let exp = &p.pps_exp_slice_height_in_ctus_minus1[i];
                    for (j, e) in exp.iter().enumerate() {
                        w.ue(
                            format!("pps_exp_slice_height_in_ctus_minus1[{i}][{j}]"),
                            (*e).into(),
                        );
                    }
                    if num_exp > 0 {
                        let heights = tile_sizes(exp, rows[ty as usize]);
                        i += heights.len() - 1;
                    }
                }
                if i < n {
                    if p.pps_tile_idx_delta_present_flag {
                        let d = p.pps_tile_idx_delta_val[i];
                        w.se(format!("pps_tile_idx_delta_val[{i}]"), d.into());
                        // Clamped: error tests write deltas leaving the picture.
                        tile_idx = (tile_idx as i32 + d).clamp(0, (nc * nr - 1) as i32) as u32;
                    } else {
                        tile_idx += p.pps_slice_width_in_tiles_minus1[i] + 1;
                        if tile_idx.is_multiple_of(nc) {
                            tile_idx += p.pps_slice_height_in_tiles_minus1[i] * nc;
                        }
                    }
                }
                i += 1;
            }
        }
        if !p.pps_rect_slice_flag
            || p.pps_single_slice_per_subpic_flag
            || p.pps_num_slices_in_pic_minus1 > 0
        {
            w.f(
                "pps_loop_filter_across_slices_enabled_flag",
                p.pps_loop_filter_across_slices_enabled_flag,
            );
        }
    }
    w.f("pps_cabac_init_present_flag", p.pps_cabac_init_present_flag);
    for i in 0..2 {
        w.ue(
            format!("pps_num_ref_idx_default_active_minus1[{i}]"),
            p.pps_num_ref_idx_default_active_minus1[i].into(),
        );
    }
    w.f("pps_rpl1_idx_present_flag", p.pps_rpl1_idx_present_flag);
    w.f("pps_weighted_pred_flag", p.pps_weighted_pred_flag);
    w.f("pps_weighted_bipred_flag", p.pps_weighted_bipred_flag);
    w.f(
        "pps_ref_wraparound_enabled_flag",
        p.pps_ref_wraparound_enabled_flag,
    );
    if p.pps_ref_wraparound_enabled_flag {
        w.ue(
            "pps_pic_width_minus_wraparound_offset",
            p.pps_pic_width_minus_wraparound_offset.into(),
        );
    }
    w.se("pps_init_qp_minus26", p.pps_init_qp_minus26.into());
    w.f(
        "pps_cu_qp_delta_enabled_flag",
        p.pps_cu_qp_delta_enabled_flag,
    );
    w.f(
        "pps_chroma_tool_offsets_present_flag",
        p.pps_chroma_tool_offsets_present_flag,
    );
    if p.pps_chroma_tool_offsets_present_flag {
        w.se("pps_cb_qp_offset", p.pps_cb_qp_offset.into());
        w.se("pps_cr_qp_offset", p.pps_cr_qp_offset.into());
        w.f(
            "pps_joint_cbcr_qp_offset_present_flag",
            p.pps_joint_cbcr_qp_offset_present_flag,
        );
        if p.pps_joint_cbcr_qp_offset_present_flag {
            w.se(
                "pps_joint_cbcr_qp_offset_value",
                p.pps_joint_cbcr_qp_offset_value.into(),
            );
        }
        w.f(
            "pps_slice_chroma_qp_offsets_present_flag",
            p.pps_slice_chroma_qp_offsets_present_flag,
        );
        w.f(
            "pps_cu_chroma_qp_offset_list_enabled_flag",
            p.pps_cu_chroma_qp_offset_list_enabled_flag,
        );
        if p.pps_cu_chroma_qp_offset_list_enabled_flag {
            w.ue(
                "pps_chroma_qp_offset_list_len_minus1",
                p.pps_chroma_qp_offset_list_len_minus1.into(),
            );
            for i in 0..=p.pps_chroma_qp_offset_list_len_minus1 as usize {
                w.se(
                    format!("pps_cb_qp_offset_list[{i}]"),
                    p.pps_cb_qp_offset_list[i].into(),
                );
                w.se(
                    format!("pps_cr_qp_offset_list[{i}]"),
                    p.pps_cr_qp_offset_list[i].into(),
                );
                if p.pps_joint_cbcr_qp_offset_present_flag {
                    w.se(
                        format!("pps_joint_cbcr_qp_offset_list[{i}]"),
                        p.pps_joint_cbcr_qp_offset_list[i].into(),
                    );
                }
            }
        }
    }
    w.f(
        "pps_deblocking_filter_control_present_flag",
        p.pps_deblocking_filter_control_present_flag,
    );
    if p.pps_deblocking_filter_control_present_flag {
        w.f(
            "pps_deblocking_filter_override_enabled_flag",
            p.pps_deblocking_filter_override_enabled_flag,
        );
        w.f(
            "pps_deblocking_filter_disabled_flag",
            p.pps_deblocking_filter_disabled_flag,
        );
        if !p.pps_no_pic_partition_flag && p.pps_deblocking_filter_override_enabled_flag {
            w.f("pps_dbf_info_in_ph_flag", p.pps_dbf_info_in_ph_flag);
        }
        if !p.pps_deblocking_filter_disabled_flag {
            w.se(
                "pps_luma_beta_offset_div2",
                p.pps_luma_beta_offset_div2.into(),
            );
            w.se("pps_luma_tc_offset_div2", p.pps_luma_tc_offset_div2.into());
            if p.pps_chroma_tool_offsets_present_flag {
                w.se("pps_cb_beta_offset_div2", p.pps_cb_beta_offset_div2.into());
                w.se("pps_cb_tc_offset_div2", p.pps_cb_tc_offset_div2.into());
                w.se("pps_cr_beta_offset_div2", p.pps_cr_beta_offset_div2.into());
                w.se("pps_cr_tc_offset_div2", p.pps_cr_tc_offset_div2.into());
            }
        }
    }
    if !p.pps_no_pic_partition_flag {
        w.f("pps_rpl_info_in_ph_flag", p.pps_rpl_info_in_ph_flag);
        w.f("pps_sao_info_in_ph_flag", p.pps_sao_info_in_ph_flag);
        w.f("pps_alf_info_in_ph_flag", p.pps_alf_info_in_ph_flag);
        if (p.pps_weighted_pred_flag || p.pps_weighted_bipred_flag) && p.pps_rpl_info_in_ph_flag {
            w.f("pps_wp_info_in_ph_flag", p.pps_wp_info_in_ph_flag);
        }
        w.f(
            "pps_qp_delta_info_in_ph_flag",
            p.pps_qp_delta_info_in_ph_flag,
        );
    }
    w.f(
        "pps_picture_header_extension_present_flag",
        p.pps_picture_header_extension_present_flag,
    );
    w.f(
        "pps_slice_header_extension_present_flag",
        p.pps_slice_header_extension_present_flag,
    );
    w.f("pps_extension_flag", p.pps_extension_flag);
    w.trailing_bits();
}

fn write_ref_pic_lists(w: &mut W, sps: &Sps, pps: &Pps, l: &RefPicLists) {
    let log2_lsb = u32::from(sps.sps_log2_max_pic_order_cnt_lsb_minus4) + 4;
    for i in 0..2 {
        let n = u32::from(sps.sps_num_ref_pic_lists[i]);
        let signalled = i == 0 || pps.pps_rpl1_idx_present_flag;
        if n > 0 && signalled {
            w.f(format!("rpl_sps_flag[{i}]"), l.rpl_sps_flag[i]);
        }
        if l.rpl_sps_flag[i] {
            if n > 1 && signalled {
                w.u(format!("rpl_idx[{i}]"), ceil_log2(n), l.rpl_idx[i].into());
            }
        } else {
            write_rpl_struct(w, &l.lists[i], n, n, sps);
        }
        let mut k = 0;
        for j in 0..l.lists[i].num_ltrp_entries() {
            if l.lists[i].ltrp_in_header_flag {
                w.u(
                    format!("poc_lsb_lt[{i}][{j}]"),
                    log2_lsb,
                    l.poc_lsb_lt[i][k].into(),
                );
                k += 1;
            }
            let present = l.delta_poc_msb_cycle_present_flag[i][j];
            w.f(
                format!("delta_poc_msb_cycle_present_flag[{i}][{j}]"),
                present,
            );
            if present {
                w.ue(
                    format!("delta_poc_msb_cycle_lt[{i}][{j}]"),
                    l.delta_poc_msb_cycle_lt[i][j].into(),
                );
            }
        }
    }
}

fn write_pred_weight_table(w: &mut W, sps: &Sps, pps: &Pps, l: &RefPicLists, t: &PredWeightTable) {
    let chroma = sps.sps_chroma_format_idc != ChromaFormat::Monochrome;
    w.ue("luma_log2_weight_denom", t.luma_log2_weight_denom.into());
    if chroma {
        w.se(
            "delta_chroma_log2_weight_denom",
            t.delta_chroma_log2_weight_denom.into(),
        );
    }
    for list in 0..2 {
        if list == 1 && !(pps.pps_weighted_bipred_flag && l.num_ref_entries(1) > 0) {
            continue;
        }
        if pps.pps_wp_info_in_ph_flag {
            w.ue(format!("num_l{list}_weights"), t.num_weights[list].into());
        }
        let n = t.num_weights[list] as usize;
        for i in 0..n {
            w.f(
                format!("luma_weight_l{list}_flag[{i}]"),
                t.luma_weight_flag[list][i],
            );
        }
        if chroma {
            for i in 0..n {
                w.f(
                    format!("chroma_weight_l{list}_flag[{i}]"),
                    t.chroma_weight_flag[list][i],
                );
            }
        }
        for i in 0..n {
            if t.luma_weight_flag[list][i] {
                w.se(
                    format!("delta_luma_weight_l{list}[{i}]"),
                    t.delta_luma_weight[list][i].into(),
                );
                w.se(
                    format!("luma_offset_l{list}[{i}]"),
                    t.luma_offset[list][i].into(),
                );
            }
            if t.chroma_weight_flag[list][i] {
                for j in 0..2 {
                    w.se(
                        format!("delta_chroma_weight_l{list}[{i}][{j}]"),
                        t.delta_chroma_weight[list][i][j].into(),
                    );
                    w.se(
                        format!("delta_chroma_offset_l{list}[{i}][{j}]"),
                        t.delta_chroma_offset[list][i][j].into(),
                    );
                }
            }
        }
    }
}

fn write_alf(w: &mut W, sps: &Sps, prefix: &str, a: &AlfParams) {
    w.f(format!("{prefix}_alf_enabled_flag"), a.enabled_flag);
    if a.enabled_flag {
        w.u(
            format!("{prefix}_num_alf_aps_ids_luma"),
            3,
            a.aps_id_luma.len() as u64,
        );
        for (i, id) in a.aps_id_luma.iter().enumerate() {
            w.u(format!("{prefix}_alf_aps_id_luma[{i}]"), 3, (*id).into());
        }
        if sps.sps_chroma_format_idc != ChromaFormat::Monochrome {
            w.f(format!("{prefix}_alf_cb_enabled_flag"), a.cb_enabled_flag);
            w.f(format!("{prefix}_alf_cr_enabled_flag"), a.cr_enabled_flag);
        }
        if a.cb_enabled_flag || a.cr_enabled_flag {
            w.u(
                format!("{prefix}_alf_aps_id_chroma"),
                3,
                a.aps_id_chroma.into(),
            );
        }
        if sps.alf.ccalf_enabled_flag {
            w.f(
                format!("{prefix}_alf_cc_cb_enabled_flag"),
                a.cc_cb_enabled_flag,
            );
            if a.cc_cb_enabled_flag {
                w.u(
                    format!("{prefix}_alf_cc_cb_aps_id"),
                    3,
                    a.cc_cb_aps_id.into(),
                );
            }
            w.f(
                format!("{prefix}_alf_cc_cr_enabled_flag"),
                a.cc_cr_enabled_flag,
            );
            if a.cc_cr_enabled_flag {
                w.u(
                    format!("{prefix}_alf_cc_cr_aps_id"),
                    3,
                    a.cc_cr_aps_id.into(),
                );
            }
        }
    }
}

fn write_deblocking_offsets(w: &mut W, pps: &Pps, prefix: &str, d: &DeblockingParams) {
    w.se(
        format!("{prefix}_luma_beta_offset_div2"),
        d.luma_beta_offset_div2.into(),
    );
    w.se(
        format!("{prefix}_luma_tc_offset_div2"),
        d.luma_tc_offset_div2.into(),
    );
    if pps.pps_chroma_tool_offsets_present_flag {
        w.se(
            format!("{prefix}_cb_beta_offset_div2"),
            d.cb_beta_offset_div2.into(),
        );
        w.se(
            format!("{prefix}_cb_tc_offset_div2"),
            d.cb_tc_offset_div2.into(),
        );
        w.se(
            format!("{prefix}_cr_beta_offset_div2"),
            d.cr_beta_offset_div2.into(),
        );
        w.se(
            format!("{prefix}_cr_tc_offset_div2"),
            d.cr_tc_offset_div2.into(),
        );
    }
}

/// `picture_header_structure()`.
pub fn write_picture_header(w: &mut W, sps: &Sps, pps: &Pps, h: &PictureHeader) {
    w.f("ph_gdr_or_irap_pic_flag", h.ph_gdr_or_irap_pic_flag);
    w.f("ph_non_ref_pic_flag", h.ph_non_ref_pic_flag);
    if h.ph_gdr_or_irap_pic_flag {
        w.f("ph_gdr_pic_flag", h.ph_gdr_pic_flag);
    }
    w.f("ph_inter_slice_allowed_flag", h.ph_inter_slice_allowed_flag);
    if h.ph_inter_slice_allowed_flag {
        w.f("ph_intra_slice_allowed_flag", h.ph_intra_slice_allowed_flag);
    }
    w.ue("ph_pic_parameter_set_id", h.ph_pic_parameter_set_id.into());
    w.u(
        "ph_pic_order_cnt_lsb",
        u32::from(sps.sps_log2_max_pic_order_cnt_lsb_minus4) + 4,
        h.ph_pic_order_cnt_lsb.into(),
    );
    if h.ph_gdr_pic_flag {
        w.ue("ph_recovery_poc_cnt", h.ph_recovery_poc_cnt.into());
    }
    let mut k = 0;
    for (i, b) in sps.sps_extra_ph_bit_present_flag.iter().enumerate() {
        if *b {
            w.f(format!("ph_extra_bit[{i}]"), h.ph_extra_bit[k]);
            k += 1;
        }
    }
    if sps.sps_poc_msb_cycle_flag {
        w.f(
            "ph_poc_msb_cycle_present_flag",
            h.ph_poc_msb_cycle_present_flag,
        );
        if h.ph_poc_msb_cycle_present_flag {
            w.u(
                "ph_poc_msb_cycle_val",
                u32::from(sps.sps_poc_msb_cycle_len_minus1) + 1,
                h.ph_poc_msb_cycle_val.into(),
            );
        }
    }
    if sps.alf.alf_enabled_flag && pps.pps_alf_info_in_ph_flag {
        write_alf(w, sps, "ph", &h.alf);
    }
    let chroma = sps.sps_chroma_format_idc != ChromaFormat::Monochrome;
    if sps.lmcs.lmcs_enabled_flag {
        w.f("ph_lmcs_enabled_flag", h.ph_lmcs_enabled_flag);
        if h.ph_lmcs_enabled_flag {
            w.u("ph_lmcs_aps_id", 2, h.ph_lmcs_aps_id.into());
            if chroma {
                w.f(
                    "ph_chroma_residual_scale_flag",
                    h.ph_chroma_residual_scale_flag,
                );
            }
        }
    }
    if sps.sps_explicit_scaling_list_enabled_flag {
        w.f(
            "ph_explicit_scaling_list_enabled_flag",
            h.ph_explicit_scaling_list_enabled_flag,
        );
        if h.ph_explicit_scaling_list_enabled_flag {
            w.u("ph_scaling_list_aps_id", 3, h.ph_scaling_list_aps_id.into());
        }
    }
    if sps.sps_virtual_boundaries_enabled_flag && !sps.sps_virtual_boundaries_present_flag {
        w.f(
            "ph_virtual_boundaries_present_flag",
            h.ph_virtual_boundaries_present_flag,
        );
        if h.ph_virtual_boundaries_present_flag {
            w.ue(
                "ph_num_ver_virtual_boundaries",
                h.ph_virtual_boundary_pos_x_minus1.len() as u64,
            );
            for (i, v) in h.ph_virtual_boundary_pos_x_minus1.iter().enumerate() {
                w.ue(
                    format!("ph_virtual_boundary_pos_x_minus1[{i}]"),
                    (*v).into(),
                );
            }
            w.ue(
                "ph_num_hor_virtual_boundaries",
                h.ph_virtual_boundary_pos_y_minus1.len() as u64,
            );
            for (i, v) in h.ph_virtual_boundary_pos_y_minus1.iter().enumerate() {
                w.ue(
                    format!("ph_virtual_boundary_pos_y_minus1[{i}]"),
                    (*v).into(),
                );
            }
        }
    }
    if pps.pps_output_flag_present_flag && !h.ph_non_ref_pic_flag {
        w.f("ph_pic_output_flag", h.ph_pic_output_flag);
    }
    if pps.pps_rpl_info_in_ph_flag {
        write_ref_pic_lists(w, sps, pps, h.ref_pic_lists.as_ref().unwrap());
    }
    if sps
        .partition
        .sps_partition_constraints_override_enabled_flag
    {
        w.f(
            "ph_partition_constraints_override_flag",
            h.ph_partition_constraints_override_flag,
        );
    }
    let pc = &h.partition;
    if h.ph_intra_slice_allowed_flag {
        if h.ph_partition_constraints_override_flag {
            w.ue(
                "ph_log2_diff_min_qt_min_cb_intra_slice_luma",
                pc.log2_diff_min_qt_min_cb_intra_slice_luma.into(),
            );
            w.ue(
                "ph_max_mtt_hierarchy_depth_intra_slice_luma",
                pc.max_mtt_hierarchy_depth_intra_slice_luma.into(),
            );
            if pc.max_mtt_hierarchy_depth_intra_slice_luma != 0 {
                w.ue(
                    "ph_log2_diff_max_bt_min_qt_intra_slice_luma",
                    pc.log2_diff_max_bt_min_qt_intra_slice_luma.into(),
                );
                w.ue(
                    "ph_log2_diff_max_tt_min_qt_intra_slice_luma",
                    pc.log2_diff_max_tt_min_qt_intra_slice_luma.into(),
                );
            }
            if sps.dual_tree.qtbtt_dual_tree_intra_flag {
                w.ue(
                    "ph_log2_diff_min_qt_min_cb_intra_slice_chroma",
                    pc.log2_diff_min_qt_min_cb_intra_slice_chroma.into(),
                );
                w.ue(
                    "ph_max_mtt_hierarchy_depth_intra_slice_chroma",
                    pc.max_mtt_hierarchy_depth_intra_slice_chroma.into(),
                );
                if pc.max_mtt_hierarchy_depth_intra_slice_chroma != 0 {
                    w.ue(
                        "ph_log2_diff_max_bt_min_qt_intra_slice_chroma",
                        pc.log2_diff_max_bt_min_qt_intra_slice_chroma.into(),
                    );
                    w.ue(
                        "ph_log2_diff_max_tt_min_qt_intra_slice_chroma",
                        pc.log2_diff_max_tt_min_qt_intra_slice_chroma.into(),
                    );
                }
            }
        }
        if pps.pps_cu_qp_delta_enabled_flag {
            w.ue(
                "ph_cu_qp_delta_subdiv_intra_slice",
                h.ph_cu_qp_delta_subdiv_intra_slice.into(),
            );
        }
        if pps.pps_cu_chroma_qp_offset_list_enabled_flag {
            w.ue(
                "ph_cu_chroma_qp_offset_subdiv_intra_slice",
                h.ph_cu_chroma_qp_offset_subdiv_intra_slice.into(),
            );
        }
    }
    if h.ph_inter_slice_allowed_flag {
        if h.ph_partition_constraints_override_flag {
            w.ue(
                "ph_log2_diff_min_qt_min_cb_inter_slice",
                pc.log2_diff_min_qt_min_cb_inter_slice.into(),
            );
            w.ue(
                "ph_max_mtt_hierarchy_depth_inter_slice",
                pc.max_mtt_hierarchy_depth_inter_slice.into(),
            );
            if pc.max_mtt_hierarchy_depth_inter_slice != 0 {
                w.ue(
                    "ph_log2_diff_max_bt_min_qt_inter_slice",
                    pc.log2_diff_max_bt_min_qt_inter_slice.into(),
                );
                w.ue(
                    "ph_log2_diff_max_tt_min_qt_inter_slice",
                    pc.log2_diff_max_tt_min_qt_inter_slice.into(),
                );
            }
        }
        if pps.pps_cu_qp_delta_enabled_flag {
            w.ue(
                "ph_cu_qp_delta_subdiv_inter_slice",
                h.ph_cu_qp_delta_subdiv_inter_slice.into(),
            );
        }
        if pps.pps_cu_chroma_qp_offset_list_enabled_flag {
            w.ue(
                "ph_cu_chroma_qp_offset_subdiv_inter_slice",
                h.ph_cu_chroma_qp_offset_subdiv_inter_slice.into(),
            );
        }
        let rpl = h.ref_pic_lists.clone().unwrap_or_default();
        if sps.sps_temporal_mvp_enabled_flag {
            w.f(
                "ph_temporal_mvp_enabled_flag",
                h.ph_temporal_mvp_enabled_flag,
            );
            if h.ph_temporal_mvp_enabled_flag && pps.pps_rpl_info_in_ph_flag {
                if rpl.num_ref_entries(1) > 0 {
                    w.f("ph_collocated_from_l0_flag", h.ph_collocated_from_l0_flag);
                }
                let list = if h.ph_collocated_from_l0_flag { 0 } else { 1 };
                if rpl.num_ref_entries(list) > 1 {
                    w.ue("ph_collocated_ref_idx", h.ph_collocated_ref_idx.into());
                }
            }
        }
        if sps.sps_mmvd_fullpel_only_enabled_flag {
            w.f("ph_mmvd_fullpel_only_flag", h.ph_mmvd_fullpel_only_flag);
        }
        if !pps.pps_rpl_info_in_ph_flag || rpl.num_ref_entries(1) > 0 {
            w.f("ph_mvd_l1_zero_flag", h.ph_mvd_l1_zero_flag);
            if sps.sps_bdof_control_present_in_ph_flag {
                w.f("ph_bdof_disabled_flag", h.ph_bdof_disabled_flag);
            }
            if sps.sps_dmvr_control_present_in_ph_flag {
                w.f("ph_dmvr_disabled_flag", h.ph_dmvr_disabled_flag);
            }
        }
        if sps.sps_prof_control_present_in_ph_flag {
            w.f("ph_prof_disabled_flag", h.ph_prof_disabled_flag);
        }
        if (pps.pps_weighted_pred_flag || pps.pps_weighted_bipred_flag)
            && pps.pps_wp_info_in_ph_flag
        {
            write_pred_weight_table(w, sps, pps, &rpl, h.pred_weight_table.as_ref().unwrap());
        }
    }
    if pps.pps_qp_delta_info_in_ph_flag {
        w.se("ph_qp_delta", h.ph_qp_delta.into());
    }
    if sps.sps_joint_cbcr_enabled_flag {
        w.f("ph_joint_cbcr_sign_flag", h.ph_joint_cbcr_sign_flag);
    }
    if sps.sps_sao_enabled_flag && pps.pps_sao_info_in_ph_flag {
        w.f("ph_sao_luma_enabled_flag", h.ph_sao_luma_enabled_flag);
        if chroma {
            w.f("ph_sao_chroma_enabled_flag", h.ph_sao_chroma_enabled_flag);
        }
    }
    if pps.pps_dbf_info_in_ph_flag {
        w.f(
            "ph_deblocking_params_present_flag",
            h.ph_deblocking_params_present_flag,
        );
    }
    if h.ph_deblocking_params_present_flag {
        if !pps.pps_deblocking_filter_disabled_flag {
            w.f(
                "ph_deblocking_filter_disabled_flag",
                h.deblocking.disabled_flag,
            );
        }
        if !h.deblocking.disabled_flag {
            write_deblocking_offsets(w, pps, "ph", &h.deblocking);
        }
    }
    if pps.pps_picture_header_extension_present_flag {
        w.ue("ph_extension_length", h.ph_extension_data_byte.len() as u64);
        for (i, b) in h.ph_extension_data_byte.iter().enumerate() {
            w.u(format!("ph_extension_data_byte[{i}]"), 8, (*b).into());
        }
    }
}

/// `picture_header_rbsp()` with its NAL unit header (type 19).
pub fn write_ph_nal(w: &mut W, sps: &Sps, pps: &Pps, h: &PictureHeader) {
    w.nal_header(19, 1);
    write_picture_header(w, sps, pps, h);
    w.trailing_bits();
}

/// `slice_header()` after the NAL unit header of type `nal_unit_type`, up to and including
/// `byte_alignment()`. `ph` is the picture header from a PH NAL unit when the slice header
/// has none. `num_slices_in_subpic` and `num_tiles` are the writer's own derivations.
#[allow(clippy::too_many_arguments)]
pub fn write_slice_header(
    w: &mut W,
    nal_unit_type: u8,
    sps: &Sps,
    pps: &Pps,
    ph: Option<&PictureHeader>,
    s: &SliceHeader,
    num_slices_in_subpic: u32,
    num_tiles: u32,
) {
    w.f(
        "sh_picture_header_in_slice_header_flag",
        s.sh_picture_header_in_slice_header_flag,
    );
    let ph = if s.sh_picture_header_in_slice_header_flag {
        let h = s.picture_header.as_ref().unwrap();
        write_picture_header(w, sps, pps, h);
        h
    } else {
        ph.unwrap()
    };
    if sps.sps_subpic_info_present_flag {
        w.u(
            "sh_subpic_id",
            u32::from(sps.sps_subpic_id_len_minus1) + 1,
            s.sh_subpic_id.into(),
        );
    }
    if pps.pps_rect_slice_flag && num_slices_in_subpic > 1 {
        w.u(
            "sh_slice_address",
            ceil_log2(num_slices_in_subpic),
            s.sh_slice_address.into(),
        );
    } else if !pps.pps_rect_slice_flag && num_tiles > 1 {
        w.u(
            "sh_slice_address",
            ceil_log2(num_tiles),
            s.sh_slice_address.into(),
        );
    }
    let mut k = 0;
    for (i, b) in sps.sps_extra_sh_bit_present_flag.iter().enumerate() {
        if *b {
            w.f(format!("sh_extra_bit[{i}]"), s.sh_extra_bit[k]);
            k += 1;
        }
    }
    if !pps.pps_rect_slice_flag && num_tiles - s.sh_slice_address > 1 {
        w.ue(
            "sh_num_tiles_in_slice_minus1",
            s.sh_num_tiles_in_slice_minus1.into(),
        );
    }
    let ty = s.sh_slice_type;
    if ph.ph_inter_slice_allowed_flag {
        let v = match ty {
            SliceType::B => 0,
            SliceType::P => 1,
            SliceType::I => 2,
        };
        w.ue("sh_slice_type", v);
    }
    if matches!(nal_unit_type, 7..=10) {
        w.f(
            "sh_no_output_of_prior_pics_flag",
            s.sh_no_output_of_prior_pics_flag,
        );
    }
    if sps.alf.alf_enabled_flag && !pps.pps_alf_info_in_ph_flag {
        write_alf(w, sps, "sh", &s.alf);
    }
    if !s.sh_picture_header_in_slice_header_flag {
        if ph.ph_lmcs_enabled_flag {
            w.f("sh_lmcs_used_flag", s.sh_lmcs_used_flag);
        }
        if ph.ph_explicit_scaling_list_enabled_flag {
            w.f(
                "sh_explicit_scaling_list_used_flag",
                s.sh_explicit_scaling_list_used_flag,
            );
        }
    }
    let idr = matches!(nal_unit_type, 7 | 8);
    if !pps.pps_rpl_info_in_ph_flag && (!idr || sps.sps_idr_rpl_present_flag) {
        write_ref_pic_lists(w, sps, pps, s.ref_pic_lists.as_ref().unwrap());
    }
    let rpl = s
        .ref_pic_lists
        .clone()
        .or_else(|| ph.ref_pic_lists.clone())
        .unwrap_or_default();
    if (ty != SliceType::I && rpl.num_ref_entries(0) > 1)
        || (ty == SliceType::B && rpl.num_ref_entries(1) > 1)
    {
        w.f(
            "sh_num_ref_idx_active_override_flag",
            s.sh_num_ref_idx_active_override_flag,
        );
        if s.sh_num_ref_idx_active_override_flag {
            for i in 0..if ty == SliceType::B { 2 } else { 1 } {
                if rpl.num_ref_entries(i) > 1 {
                    w.ue(
                        format!("sh_num_ref_idx_active_minus1[{i}]"),
                        s.sh_num_ref_idx_active_minus1[i].into(),
                    );
                }
            }
        }
    }
    if ty != SliceType::I {
        if pps.pps_cabac_init_present_flag {
            w.f("sh_cabac_init_flag", s.sh_cabac_init_flag);
        }
        if ph.ph_temporal_mvp_enabled_flag && !pps.pps_rpl_info_in_ph_flag {
            if ty == SliceType::B {
                w.f("sh_collocated_from_l0_flag", s.sh_collocated_from_l0_flag);
            }
            let list = if s.sh_collocated_from_l0_flag { 0 } else { 1 };
            if s.num_ref_idx_active[list] > 1 {
                w.ue("sh_collocated_ref_idx", s.sh_collocated_ref_idx.into());
            }
        }
        if !pps.pps_wp_info_in_ph_flag
            && ((pps.pps_weighted_pred_flag && ty == SliceType::P)
                || (pps.pps_weighted_bipred_flag && ty == SliceType::B))
        {
            write_pred_weight_table(w, sps, pps, &rpl, s.pred_weight_table.as_ref().unwrap());
        }
    }
    if !pps.pps_qp_delta_info_in_ph_flag {
        w.se("sh_qp_delta", s.sh_qp_delta.into());
    }
    if pps.pps_slice_chroma_qp_offsets_present_flag {
        w.se("sh_cb_qp_offset", s.sh_cb_qp_offset.into());
        w.se("sh_cr_qp_offset", s.sh_cr_qp_offset.into());
        if sps.sps_joint_cbcr_enabled_flag {
            w.se("sh_joint_cbcr_qp_offset", s.sh_joint_cbcr_qp_offset.into());
        }
    }
    if pps.pps_cu_chroma_qp_offset_list_enabled_flag {
        w.f(
            "sh_cu_chroma_qp_offset_enabled_flag",
            s.sh_cu_chroma_qp_offset_enabled_flag,
        );
    }
    if sps.sps_sao_enabled_flag && !pps.pps_sao_info_in_ph_flag {
        w.f("sh_sao_luma_used_flag", s.sh_sao_luma_used_flag);
        if sps.sps_chroma_format_idc != ChromaFormat::Monochrome {
            w.f("sh_sao_chroma_used_flag", s.sh_sao_chroma_used_flag);
        }
    }
    if pps.pps_deblocking_filter_override_enabled_flag && !pps.pps_dbf_info_in_ph_flag {
        w.f(
            "sh_deblocking_params_present_flag",
            s.sh_deblocking_params_present_flag,
        );
    }
    if s.sh_deblocking_params_present_flag {
        if !pps.pps_deblocking_filter_disabled_flag {
            w.f(
                "sh_deblocking_filter_disabled_flag",
                s.deblocking.disabled_flag,
            );
        }
        if !s.deblocking.disabled_flag {
            write_deblocking_offsets(w, pps, "sh", &s.deblocking);
        }
    }
    if sps.sps_dep_quant_enabled_flag {
        w.f("sh_dep_quant_used_flag", s.sh_dep_quant_used_flag);
    }
    if sps.sps_sign_data_hiding_enabled_flag && !s.sh_dep_quant_used_flag {
        w.f(
            "sh_sign_data_hiding_used_flag",
            s.sh_sign_data_hiding_used_flag,
        );
    }
    if sps.sps_transform_skip_enabled_flag
        && !s.sh_dep_quant_used_flag
        && !s.sh_sign_data_hiding_used_flag
    {
        w.f(
            "sh_ts_residual_coding_disabled_flag",
            s.sh_ts_residual_coding_disabled_flag,
        );
    }
    if !s.sh_ts_residual_coding_disabled_flag && sps.sps_ts_residual_coding_rice_present_in_sh_flag
    {
        w.u(
            "sh_ts_residual_coding_rice_idx_minus1",
            3,
            s.sh_ts_residual_coding_rice_idx_minus1.into(),
        );
    }
    if sps.sps_reverse_last_sig_coeff_enabled_flag {
        w.f(
            "sh_reverse_last_sig_coeff_flag",
            s.sh_reverse_last_sig_coeff_flag,
        );
    }
    if pps.pps_slice_header_extension_present_flag {
        w.ue(
            "sh_slice_header_extension_length",
            s.sh_slice_header_extension_data_byte.len() as u64,
        );
        for (i, b) in s.sh_slice_header_extension_data_byte.iter().enumerate() {
            w.u(
                format!("sh_slice_header_extension_data_byte[{i}]"),
                8,
                (*b).into(),
            );
        }
    }
    if sps.sps_entry_point_offsets_present_flag && !s.sh_entry_point_offset_minus1.is_empty() {
        w.ue(
            "sh_entry_offset_len_minus1",
            s.sh_entry_offset_len_minus1.into(),
        );
        for (i, o) in s.sh_entry_point_offset_minus1.iter().enumerate() {
            w.u(
                format!("sh_entry_point_offset_minus1[{i}]"),
                s.sh_entry_offset_len_minus1 + 1,
                (*o).into(),
            );
        }
    }
    w.byte_alignment();
}
