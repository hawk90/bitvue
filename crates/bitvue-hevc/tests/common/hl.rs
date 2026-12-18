//! Test-side writers of the PPS and the slice segment header (#1120), after FFmpeg's
//! `cbs_h265_syntax_template.c` like the VPS / SPS writers, with FFmpeg's `trace_headers` names.

use super::{ceil_log2, has_chroma, write_scaling_list_data, write_st_ref_pic_set, W};
use bitvue_hevc::slice::PredWeightTable;
use bitvue_hevc::{
    ColourMappingTable, NalUnitType, Pps, PpsMultilayerExtension, PpsSccExtension, SliceHeader,
    SliceType, Sps,
};

// ---------------------------------------------------------------------------
// pic_parameter_set_rbsp() (7.3.2.3)
// ---------------------------------------------------------------------------

fn write_colour_mapping_octants(
    w: &mut W,
    t: &ColourMappingTable,
    inp_depth: u32,
    idx: [u32; 3],
    inp_length: u32,
) {
    let depth = u32::from(t.cm_octant_depth);
    let part_num_y = 1u32 << t.cm_y_part_num_log2;
    let split = if inp_depth < depth {
        // Only the top octant can be split (cm_octant_depth <= 1).
        let s = inp_depth == 0 && t.split_octant_flag;
        w.f(format!("split_octant_flag[{inp_depth}]"), s);
        s
    } else {
        false
    };
    if split {
        for k in 0..2 {
            for m in 0..2 {
                for n in 0..2 {
                    write_colour_mapping_octants(
                        w,
                        t,
                        inp_depth + 1,
                        [
                            idx[0] + part_num_y * k * inp_length / 2,
                            idx[1] + m * inp_length / 2,
                            idx[2] + n * inp_length / 2,
                        ],
                        inp_length / 2,
                    );
                }
            }
        }
        return;
    }
    let res_bits = (10 + i32::from(t.luma_bit_depth_cm_input_minus8)
        - i32::from(t.luma_bit_depth_cm_output_minus8)
        - i32::from(t.cm_res_quant_bits)
        - (i32::from(t.cm_delta_flc_bits_minus1) + 1))
        .max(0) as u32;
    let [_, cb, cr] = idx;
    for i in 0..part_num_y {
        let y = idx[0] + (i << (depth - inp_depth));
        for j in 0..4u8 {
            let r = t
                .coded_res
                .iter()
                .find(|r| r.idx == [y, cb, cr] && r.vertex == j);
            w.f(format!("coded_res_flag[{y}][{cb}][{cr}][{j}]"), r.is_some());
            let Some(r) = r else { continue };
            for c in 0..3 {
                w.ue(
                    format!("res_coeff_q[{y}][{cb}][{cr}][{j}][{c}]"),
                    u64::from(r.res_coeff_q[c]),
                );
                if res_bits > 0 {
                    w.u(
                        format!("res_coeff_r[{y}][{cb}][{cr}][{j}][{c}]"),
                        res_bits,
                        u64::from(r.res_coeff_r[c]),
                    );
                }
                if r.res_coeff_q[c] != 0 || r.res_coeff_r[c] != 0 {
                    // FFmpeg's ub(1, ...) logs the name unsubstituted.
                    w.f(
                        "res_coeff_s[idx_shift_y][idx_cb][idx_cr][j][c]",
                        r.res_coeff_s[c],
                    );
                }
            }
        }
    }
}

fn write_colour_mapping_table(w: &mut W, t: &ColourMappingTable) {
    w.ue(
        "num_cm_ref_layers_minus1",
        t.cm_ref_layer_id.len() as u64 - 1,
    );
    for (i, &id) in t.cm_ref_layer_id.iter().enumerate() {
        w.u(format!("cm_ref_layer_id[{i}]"), 6, u64::from(id));
    }
    w.u("cm_octant_depth", 2, u64::from(t.cm_octant_depth));
    w.u("cm_y_part_num_log2", 2, u64::from(t.cm_y_part_num_log2));
    w.ue(
        "luma_bit_depth_cm_input_minus8",
        u64::from(t.luma_bit_depth_cm_input_minus8),
    );
    w.ue(
        "chroma_bit_depth_cm_input_minus8",
        u64::from(t.chroma_bit_depth_cm_input_minus8),
    );
    w.ue(
        "luma_bit_depth_cm_output_minus8",
        u64::from(t.luma_bit_depth_cm_output_minus8),
    );
    w.ue(
        "chroma_bit_depth_cm_output_minus8",
        u64::from(t.chroma_bit_depth_cm_output_minus8),
    );
    w.u("cm_res_quant_bits", 2, u64::from(t.cm_res_quant_bits));
    w.u(
        "cm_delta_flc_bits_minus1",
        2,
        u64::from(t.cm_delta_flc_bits_minus1),
    );
    if t.cm_octant_depth == 1 {
        w.se(
            "cm_adapt_threshold_u_delta",
            i64::from(t.cm_adapt_threshold_u_delta),
        );
        w.se(
            "cm_adapt_threshold_v_delta",
            i64::from(t.cm_adapt_threshold_v_delta),
        );
    }
    write_colour_mapping_octants(w, t, 0, [0, 0, 0], 1 << t.cm_octant_depth);
}

fn write_pps_multilayer_extension(w: &mut W, e: &PpsMultilayerExtension) {
    w.f("poc_reset_info_present_flag", e.poc_reset_info_present_flag);
    w.f("pps_infer_scaling_list_flag", e.pps_infer_scaling_list_flag);
    if e.pps_infer_scaling_list_flag {
        w.u(
            "pps_scaling_list_ref_layer_id",
            6,
            u64::from(e.pps_scaling_list_ref_layer_id),
        );
    }
    w.ue("num_ref_loc_offsets", e.ref_loc_offsets.len() as u64);
    for (i, o) in e.ref_loc_offsets.iter().enumerate() {
        let id = o.ref_loc_offset_layer_id;
        w.u(format!("ref_loc_offset_layer_id[{i}]"), 6, u64::from(id));
        let sides = ["left", "top", "right", "bottom"];
        w.f(
            format!("scaled_ref_layer_offset_present_flag[{i}]"),
            o.scaled_ref_layer_offset.is_some(),
        );
        if let Some(v) = o.scaled_ref_layer_offset {
            for (side, v) in sides.iter().zip(v) {
                w.se(
                    format!("scaled_ref_layer_{side}_offset[{id}]"),
                    i64::from(v),
                );
            }
        }
        w.f(
            format!("ref_region_offset_present_flag[{i}]"),
            o.ref_region_offset.is_some(),
        );
        if let Some(v) = o.ref_region_offset {
            for (side, v) in sides.iter().zip(v) {
                w.se(format!("ref_region_{side}_offset[{id}]"), i64::from(v));
            }
        }
        w.f(
            format!("resample_phase_set_present_flag[{i}]"),
            o.resample_phase_set.is_some(),
        );
        if let Some(v) = o.resample_phase_set {
            for (name, v) in [
                "phase_hor_luma",
                "phase_ver_luma",
                "phase_hor_chroma_plus8",
                "phase_ver_chroma_plus8",
            ]
            .iter()
            .zip(v)
            {
                w.ue(format!("{name}[{id}]"), u64::from(v));
            }
        }
    }
    w.f(
        "colour_mapping_enabled_flag",
        e.colour_mapping_table.is_some(),
    );
    if let Some(t) = &e.colour_mapping_table {
        write_colour_mapping_table(w, t);
    }
}

fn write_pps_scc_extension(w: &mut W, e: &PpsSccExtension) {
    w.f(
        "pps_curr_pic_ref_enabled_flag",
        e.pps_curr_pic_ref_enabled_flag,
    );
    w.f(
        "residual_adaptive_colour_transform_enabled_flag",
        e.residual_adaptive_colour_transform_enabled_flag,
    );
    if e.residual_adaptive_colour_transform_enabled_flag {
        w.f(
            "pps_slice_act_qp_offsets_present_flag",
            e.pps_slice_act_qp_offsets_present_flag,
        );
        w.se(
            "pps_act_y_qp_offset_plus5",
            i64::from(e.pps_act_y_qp_offset_plus5),
        );
        w.se(
            "pps_act_cb_qp_offset_plus5",
            i64::from(e.pps_act_cb_qp_offset_plus5),
        );
        w.se(
            "pps_act_cr_qp_offset_plus3",
            i64::from(e.pps_act_cr_qp_offset_plus3),
        );
    }
    w.f(
        "pps_palette_predictor_initializer_present_flag",
        e.pps_palette_predictor_initializers_present_flag,
    );
    if e.pps_palette_predictor_initializers_present_flag {
        let n = e.pps_num_palette_predictor_initializers;
        w.ue("pps_num_palette_predictor_initializer", u64::from(n));
        if n > 0 {
            w.f("monochrome_palette_flag", e.monochrome_palette_flag);
            w.ue(
                "luma_bit_depth_entry_minus8",
                u64::from(e.luma_bit_depth_entry_minus8),
            );
            if !e.monochrome_palette_flag {
                w.ue(
                    "chroma_bit_depth_entry_minus8",
                    u64::from(e.chroma_bit_depth_entry_minus8),
                );
            }
            let comps = if e.monochrome_palette_flag { 1 } else { 3 };
            for comp in 0..comps {
                let bits = 8 + u32::from(if comp == 0 {
                    e.luma_bit_depth_entry_minus8
                } else {
                    e.chroma_bit_depth_entry_minus8
                });
                for i in 0..n as usize {
                    w.u(
                        format!("pps_palette_predictor_initializers[{comp}][{i}]"),
                        bits,
                        u64::from(e.pps_palette_predictor_initializers[comp][i]),
                    );
                }
            }
        }
    }
}

pub fn write_pps(w: &mut W, p: &Pps) {
    w.ue(
        "pps_pic_parameter_set_id",
        u64::from(p.pps_pic_parameter_set_id),
    );
    w.ue(
        "pps_seq_parameter_set_id",
        u64::from(p.pps_seq_parameter_set_id),
    );
    w.f(
        "dependent_slice_segments_enabled_flag",
        p.dependent_slice_segments_enabled_flag,
    );
    w.f("output_flag_present_flag", p.output_flag_present_flag);
    w.u(
        "num_extra_slice_header_bits",
        3,
        u64::from(p.num_extra_slice_header_bits),
    );
    w.f(
        "sign_data_hiding_enabled_flag",
        p.sign_data_hiding_enabled_flag,
    );
    w.f("cabac_init_present_flag", p.cabac_init_present_flag);
    w.ue(
        "num_ref_idx_l0_default_active_minus1",
        u64::from(p.num_ref_idx_l0_default_active_minus1),
    );
    w.ue(
        "num_ref_idx_l1_default_active_minus1",
        u64::from(p.num_ref_idx_l1_default_active_minus1),
    );
    w.se("init_qp_minus26", i64::from(p.init_qp_minus26));
    w.f("constrained_intra_pred_flag", p.constrained_intra_pred_flag);
    w.f("transform_skip_enabled_flag", p.transform_skip_enabled_flag);
    w.f("cu_qp_delta_enabled_flag", p.cu_qp_delta_enabled_flag);
    if p.cu_qp_delta_enabled_flag {
        w.ue(
            "diff_cu_qp_delta_depth",
            u64::from(p.diff_cu_qp_delta_depth),
        );
    }
    w.se("pps_cb_qp_offset", i64::from(p.pps_cb_qp_offset));
    w.se("pps_cr_qp_offset", i64::from(p.pps_cr_qp_offset));
    w.f(
        "pps_slice_chroma_qp_offsets_present_flag",
        p.pps_slice_chroma_qp_offsets_present_flag,
    );
    w.f("weighted_pred_flag", p.weighted_pred_flag);
    w.f("weighted_bipred_flag", p.weighted_bipred_flag);
    w.f(
        "transquant_bypass_enabled_flag",
        p.transquant_bypass_enabled_flag,
    );
    w.f("tiles_enabled_flag", p.tiles_enabled_flag);
    w.f(
        "entropy_coding_sync_enabled_flag",
        p.entropy_coding_sync_enabled_flag,
    );
    if p.tiles_enabled_flag {
        let t = p.tile_config.as_ref().unwrap();
        w.ue(
            "num_tile_columns_minus1",
            u64::from(t.num_tile_columns_minus1),
        );
        w.ue("num_tile_rows_minus1", u64::from(t.num_tile_rows_minus1));
        w.f("uniform_spacing_flag", t.uniform_spacing_flag);
        if !t.uniform_spacing_flag {
            for i in 0..usize::from(t.num_tile_columns_minus1) {
                w.ue(
                    format!("column_width_minus1[{i}]"),
                    u64::from(t.column_width_minus1[i]),
                );
            }
            for i in 0..usize::from(t.num_tile_rows_minus1) {
                w.ue(
                    format!("row_height_minus1[{i}]"),
                    u64::from(t.row_height_minus1[i]),
                );
            }
        }
        w.f(
            "loop_filter_across_tiles_enabled_flag",
            p.loop_filter_across_tiles_enabled_flag,
        );
    }
    w.f(
        "pps_loop_filter_across_slices_enabled_flag",
        p.pps_loop_filter_across_slices_enabled_flag,
    );
    w.f(
        "deblocking_filter_control_present_flag",
        p.deblocking_filter_control_present_flag,
    );
    if p.deblocking_filter_control_present_flag {
        w.f(
            "deblocking_filter_override_enabled_flag",
            p.deblocking_filter_override_enabled_flag,
        );
        w.f(
            "pps_deblocking_filter_disabled_flag",
            p.pps_deblocking_filter_disabled_flag,
        );
        if !p.pps_deblocking_filter_disabled_flag {
            w.se("pps_beta_offset_div2", i64::from(p.pps_beta_offset_div2));
            w.se("pps_tc_offset_div2", i64::from(p.pps_tc_offset_div2));
        }
    }
    w.f(
        "pps_scaling_list_data_present_flag",
        p.pps_scaling_list_data_present_flag,
    );
    if p.pps_scaling_list_data_present_flag {
        write_scaling_list_data(w, p.scaling_list_data.as_ref().unwrap());
    }
    w.f(
        "lists_modification_present_flag",
        p.lists_modification_present_flag,
    );
    w.ue(
        "log2_parallel_merge_level_minus2",
        u64::from(p.log2_parallel_merge_level_minus2),
    );
    w.f(
        "slice_segment_header_extension_present_flag",
        p.slice_segment_header_extension_present_flag,
    );
    w.f("pps_extension_present_flag", p.pps_extension_present_flag);
    if p.pps_extension_present_flag {
        w.f("pps_range_extension_flag", p.pps_range_extension_flag);
        w.f(
            "pps_multilayer_extension_flag",
            p.pps_multilayer_extension_flag,
        );
        w.f("pps_3d_extension_flag", p.pps_3d_extension_flag);
        w.f("pps_scc_extension_flag", p.pps_scc_extension_flag);
        w.u("pps_extension_4bits", 4, u64::from(p.pps_extension_4bits));
    }
    if p.pps_range_extension_flag {
        let r = p.range.as_ref().unwrap();
        if p.transform_skip_enabled_flag {
            w.ue(
                "log2_max_transform_skip_block_size_minus2",
                u64::from(r.log2_max_transform_skip_block_size_minus2),
            );
        }
        w.f(
            "cross_component_prediction_enabled_flag",
            r.cross_component_prediction_enabled_flag,
        );
        w.f(
            "chroma_qp_offset_list_enabled_flag",
            r.chroma_qp_offset_list_enabled_flag,
        );
        if r.chroma_qp_offset_list_enabled_flag {
            w.ue(
                "diff_cu_chroma_qp_offset_depth",
                u64::from(r.diff_cu_chroma_qp_offset_depth),
            );
            w.ue(
                "chroma_qp_offset_list_len_minus1",
                u64::from(r.chroma_qp_offset_list_len_minus1),
            );
            for i in 0..=r.chroma_qp_offset_list_len_minus1 as usize {
                w.se(
                    format!("cb_qp_offset_list[{i}]"),
                    i64::from(r.cb_qp_offset_list[i]),
                );
                w.se(
                    format!("cr_qp_offset_list[{i}]"),
                    i64::from(r.cr_qp_offset_list[i]),
                );
            }
        }
        w.ue(
            "log2_sao_offset_scale_luma",
            u64::from(r.log2_sao_offset_scale_luma),
        );
        w.ue(
            "log2_sao_offset_scale_chroma",
            u64::from(r.log2_sao_offset_scale_chroma),
        );
    }
    if p.pps_multilayer_extension_flag {
        write_pps_multilayer_extension(w, p.multilayer.as_ref().unwrap());
    }
    assert!(
        !p.pps_3d_extension_flag,
        "FFmpeg does not read pps_3d_extension()"
    );
    if p.pps_scc_extension_flag {
        write_pps_scc_extension(w, p.scc.as_ref().unwrap());
    }
    if p.pps_extension_4bits != 0 {
        w.extension_data(&p.pps_extension_data_flag);
    }
    w.trailing_bits();
}

// ---------------------------------------------------------------------------
// slice_segment_header() (7.3.6.1), pred_weight_table() (7.3.6.3)
// ---------------------------------------------------------------------------

/// One list of pred_weight_table(), in FFmpeg's order: the luma flags, the chroma flags, then
/// the weights and offsets of every entry.
fn write_pred_weights(w: &mut W, t: &PredWeightTable, list: usize, n: usize, chroma: bool) {
    let (lflags, cflags, lw, lo, cw, co) = if list == 0 {
        (
            &t.luma_weight_l0_flag,
            &t.chroma_weight_l0_flag,
            &t.luma_weight_l0,
            &t.luma_offset_l0,
            &t.chroma_weight_l0,
            &t.chroma_offset_l0,
        )
    } else {
        (
            &t.luma_weight_l1_flag,
            &t.chroma_weight_l1_flag,
            &t.luma_weight_l1,
            &t.luma_offset_l1,
            &t.chroma_weight_l1,
            &t.chroma_offset_l1,
        )
    };
    let luma_denom = i64::from(t.luma_log2_weight_denom);
    let chroma_denom = luma_denom + i64::from(t.delta_chroma_log2_weight_denom);
    for i in 0..n {
        w.f(format!("luma_weight_l{list}_flag[{i}]"), lflags[i]);
    }
    if chroma {
        for i in 0..n {
            w.f(format!("chroma_weight_l{list}_flag[{i}]"), cflags[i]);
        }
    }
    for i in 0..n {
        if lflags[i] {
            w.se(
                format!("delta_luma_weight_l{list}[{i}]"),
                i64::from(lw[i]) - (1 << luma_denom),
            );
            w.se(format!("luma_offset_l{list}[{i}]"), i64::from(lo[i]));
        }
        if chroma && cflags[i] {
            for j in 0..2 {
                w.se(
                    format!("delta_chroma_weight_l{list}[{i}][{j}]"),
                    i64::from(cw[i][j]) - (1 << chroma_denom),
                );
                w.se(
                    format!("chroma_offset_l{list}[{i}][{j}]"),
                    i64::from(co[i][j]),
                );
            }
        }
    }
}

/// slice_segment_header() through byte_alignment() (after the NAL unit header).
pub fn write_slice_header(w: &mut W, nal_type: NalUnitType, sps: &Sps, pps: &Pps, h: &SliceHeader) {
    let nut = nal_type as u8;
    w.f(
        "first_slice_segment_in_pic_flag",
        h.first_slice_segment_in_pic_flag,
    );
    if (16..=23).contains(&nut) {
        w.f(
            "no_output_of_prior_pics_flag",
            h.no_output_of_prior_pics_flag,
        );
    }
    w.ue(
        "slice_pic_parameter_set_id",
        u64::from(h.slice_pic_parameter_set_id),
    );
    let pic_size_in_ctbs = sps.pic_width_in_ctbs() * sps.pic_height_in_ctbs();
    if !h.first_slice_segment_in_pic_flag {
        if pps.dependent_slice_segments_enabled_flag {
            w.f(
                "dependent_slice_segment_flag",
                h.dependent_slice_segment_flag,
            );
        }
        w.u(
            "slice_segment_address",
            ceil_log2(pic_size_in_ctbs),
            u64::from(h.slice_segment_address),
        );
    }
    if !h.dependent_slice_segment_flag {
        write_independent_fields(w, nut, sps, pps, h);
    }
    if pps.tiles_enabled_flag || pps.entropy_coding_sync_enabled_flag {
        w.ue(
            "num_entry_point_offsets",
            u64::from(h.num_entry_point_offsets),
        );
        if h.num_entry_point_offsets > 0 {
            w.ue("offset_len_minus1", u64::from(h.offset_len_minus1));
            assert_eq!(
                h.entry_point_offset_minus1.len(),
                h.num_entry_point_offsets as usize
            );
            for (i, &o) in h.entry_point_offset_minus1.iter().enumerate() {
                w.u(
                    format!("entry_point_offset_minus1[{i}]"),
                    u32::from(h.offset_len_minus1) + 1,
                    u64::from(o),
                );
            }
        }
    }
    if pps.slice_segment_header_extension_present_flag {
        w.ue(
            "slice_segment_header_extension_length",
            u64::from(h.slice_segment_header_extension_length),
        );
        for (i, &b) in h
            .slice_segment_header_extension_data_byte
            .iter()
            .enumerate()
        {
            w.u(
                format!("slice_segment_header_extension_data_byte[{i}]"),
                8,
                u64::from(b),
            );
        }
    }
    w.byte_alignment();
}

fn write_independent_fields(w: &mut W, nut: u8, sps: &Sps, pps: &Pps, h: &SliceHeader) {
    assert_eq!(
        h.slice_reserved_flag.len(),
        usize::from(pps.num_extra_slice_header_bits)
    );
    for (i, &f) in h.slice_reserved_flag.iter().enumerate() {
        w.f(format!("slice_reserved_flag[{i}]"), f);
    }
    w.ue("slice_type", h.slice_type as u64);
    if pps.output_flag_present_flag {
        w.f("pic_output_flag", h.pic_output_flag);
    }
    if sps.separate_colour_plane_flag {
        w.u("colour_plane_id", 2, u64::from(h.colour_plane_id));
    }
    let mut num_pic_total_curr = 0u32;
    let mut slice_temporal_mvp = false;
    if nut != 19 && nut != 20 {
        w.u(
            "slice_pic_order_cnt_lsb",
            u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4,
            u64::from(h.slice_pic_order_cnt_lsb),
        );
        w.f(
            "short_term_ref_pic_set_sps_flag",
            h.short_term_ref_pic_set_sps_flag,
        );
        let num_sets = sps.st_ref_pic_sets.len();
        let rps = if !h.short_term_ref_pic_set_sps_flag {
            let set = h.st_ref_pic_set.as_ref().unwrap();
            write_st_ref_pic_set(w, set, num_sets, num_sets, &sps.st_ref_pic_sets);
            set
        } else {
            if num_sets > 1 {
                w.u(
                    "short_term_ref_pic_set_idx",
                    ceil_log2(num_sets as u32),
                    u64::from(h.short_term_ref_pic_set_idx),
                );
            }
            &sps.st_ref_pic_sets[usize::from(h.short_term_ref_pic_set_idx)]
        };
        num_pic_total_curr += rps.num_used_by_curr() as u32;
        if sps.long_term_ref_pics_present_flag {
            let num_lt_sps = sps.lt_ref_pic_poc_lsb_sps.len() as u32;
            if num_lt_sps > 0 {
                w.ue("num_long_term_sps", u64::from(h.num_long_term_sps));
            }
            w.ue("num_long_term_pics", u64::from(h.num_long_term_pics));
            let n_sps = usize::from(h.num_long_term_sps);
            for i in 0..n_sps + usize::from(h.num_long_term_pics) {
                if i < n_sps {
                    let idx = h.lt_idx_sps[i];
                    if num_lt_sps > 1 {
                        w.u(
                            format!("lt_idx_sps[{i}]"),
                            ceil_log2(num_lt_sps),
                            u64::from(idx),
                        );
                    }
                    if sps.used_by_curr_pic_lt_sps_flag[usize::from(idx)] {
                        num_pic_total_curr += 1;
                    }
                } else {
                    w.u(
                        format!("poc_lsb_lt[{i}]"),
                        u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4,
                        u64::from(h.poc_lsb_lt[i]),
                    );
                    w.f(
                        format!("used_by_curr_pic_lt_flag[{i}]"),
                        h.used_by_curr_pic_lt[i],
                    );
                    if h.used_by_curr_pic_lt[i] {
                        num_pic_total_curr += 1;
                    }
                }
                w.f(
                    format!("delta_poc_msb_present_flag[{i}]"),
                    h.delta_poc_msb_present_flag[i],
                );
                if h.delta_poc_msb_present_flag[i] {
                    w.ue(
                        format!("delta_poc_msb_cycle_lt[{i}]"),
                        u64::from(h.delta_poc_msb_cycle_lt[i]),
                    );
                }
            }
        }
        if sps.sps_temporal_mvp_enabled_flag {
            w.f(
                "slice_temporal_mvp_enabled_flag",
                h.slice_temporal_mvp_enabled_flag,
            );
            slice_temporal_mvp = h.slice_temporal_mvp_enabled_flag;
        }
        if pps
            .scc
            .as_ref()
            .is_some_and(|e| e.pps_curr_pic_ref_enabled_flag)
        {
            num_pic_total_curr += 1;
        }
    }
    if sps.sample_adaptive_offset_enabled_flag {
        w.f("slice_sao_luma_flag", h.slice_sao_luma_flag);
        if has_chroma(sps) {
            w.f("slice_sao_chroma_flag", h.slice_sao_chroma_flag);
        }
    }
    let is_b = h.slice_type == SliceType::B;
    if h.slice_type != SliceType::I {
        w.f(
            "num_ref_idx_active_override_flag",
            h.num_ref_idx_active_override_flag,
        );
        if h.num_ref_idx_active_override_flag {
            w.ue(
                "num_ref_idx_l0_active_minus1",
                u64::from(h.num_ref_idx_l0_active_minus1),
            );
            if is_b {
                w.ue(
                    "num_ref_idx_l1_active_minus1",
                    u64::from(h.num_ref_idx_l1_active_minus1),
                );
            }
        }
        if pps.lists_modification_present_flag && num_pic_total_curr > 1 {
            let m = h.ref_pic_list_modification.as_ref().unwrap();
            let bits = ceil_log2(num_pic_total_curr);
            w.f(
                "ref_pic_list_modification_flag_l0",
                m.ref_pic_list_modification_flag_l0,
            );
            if m.ref_pic_list_modification_flag_l0 {
                for i in 0..=usize::from(h.num_ref_idx_l0_active_minus1) {
                    w.u(
                        format!("list_entry_l0[{i}]"),
                        bits,
                        u64::from(m.list_entry_l0[i]),
                    );
                }
            }
            if is_b {
                w.f(
                    "ref_pic_list_modification_flag_l1",
                    m.ref_pic_list_modification_flag_l1,
                );
                if m.ref_pic_list_modification_flag_l1 {
                    for i in 0..=usize::from(h.num_ref_idx_l1_active_minus1) {
                        w.u(
                            format!("list_entry_l1[{i}]"),
                            bits,
                            u64::from(m.list_entry_l1[i]),
                        );
                    }
                }
            }
        }
        if is_b {
            w.f("mvd_l1_zero_flag", h.mvd_l1_zero_flag);
        }
        if pps.cabac_init_present_flag {
            w.f("cabac_init_flag", h.cabac_init_flag);
        }
        if slice_temporal_mvp {
            if is_b {
                w.f("collocated_from_l0_flag", h.collocated_from_l0_flag);
            }
            let n = if h.collocated_from_l0_flag {
                h.num_ref_idx_l0_active_minus1
            } else {
                h.num_ref_idx_l1_active_minus1
            };
            if n > 0 {
                w.ue("collocated_ref_idx", u64::from(h.collocated_ref_idx));
            }
        }
        if (pps.weighted_pred_flag && h.slice_type == SliceType::P)
            || (pps.weighted_bipred_flag && is_b)
        {
            let t = h.pred_weight_table.as_ref().unwrap();
            let chroma = has_chroma(sps);
            w.ue(
                "luma_log2_weight_denom",
                u64::from(t.luma_log2_weight_denom),
            );
            if chroma {
                w.se(
                    "delta_chroma_log2_weight_denom",
                    i64::from(t.delta_chroma_log2_weight_denom),
                );
            }
            write_pred_weights(
                w,
                t,
                0,
                usize::from(h.num_ref_idx_l0_active_minus1) + 1,
                chroma,
            );
            if is_b {
                write_pred_weights(
                    w,
                    t,
                    1,
                    usize::from(h.num_ref_idx_l1_active_minus1) + 1,
                    chroma,
                );
            }
        }
        w.ue(
            "five_minus_max_num_merge_cand",
            u64::from(h.five_minus_max_num_merge_cand),
        );
        let mv_res = sps
            .sps_extension
            .scc
            .as_ref()
            .map_or(0, |e| e.motion_vector_resolution_control_idc);
        if mv_res == 2 {
            w.f("use_integer_mv_flag", h.use_integer_mv_flag);
        }
    }
    w.se("slice_qp_delta", i64::from(h.slice_qp_delta));
    if pps.pps_slice_chroma_qp_offsets_present_flag {
        w.se("slice_cb_qp_offset", i64::from(h.slice_cb_qp_offset));
        w.se("slice_cr_qp_offset", i64::from(h.slice_cr_qp_offset));
    }
    if pps
        .scc
        .as_ref()
        .is_some_and(|e| e.pps_slice_act_qp_offsets_present_flag)
    {
        w.se("slice_act_y_qp_offset", i64::from(h.slice_act_y_qp_offset));
        w.se(
            "slice_act_cb_qp_offset",
            i64::from(h.slice_act_cb_qp_offset),
        );
        w.se(
            "slice_act_cr_qp_offset",
            i64::from(h.slice_act_cr_qp_offset),
        );
    }
    if pps.chroma_qp_offset_list_enabled_flag {
        w.f(
            "cu_chroma_qp_offset_enabled_flag",
            h.cu_chroma_qp_offset_enabled_flag,
        );
    }
    if pps.deblocking_filter_override_enabled_flag {
        w.f(
            "deblocking_filter_override_flag",
            h.deblocking_filter_override_flag,
        );
    }
    if h.deblocking_filter_override_flag {
        w.f(
            "slice_deblocking_filter_disabled_flag",
            h.slice_deblocking_filter_disabled_flag,
        );
        if !h.slice_deblocking_filter_disabled_flag {
            w.se(
                "slice_beta_offset_div2",
                i64::from(h.slice_beta_offset_div2),
            );
            w.se("slice_tc_offset_div2", i64::from(h.slice_tc_offset_div2));
        }
    }
    let deblocking_disabled = if h.deblocking_filter_override_flag {
        h.slice_deblocking_filter_disabled_flag
    } else {
        pps.pps_deblocking_filter_disabled_flag
    };
    if pps.pps_loop_filter_across_slices_enabled_flag
        && (h.slice_sao_luma_flag || h.slice_sao_chroma_flag || !deblocking_disabled)
    {
        w.f(
            "slice_loop_filter_across_slices_enabled_flag",
            h.slice_loop_filter_across_slices_enabled_flag,
        );
    }
}
