//! Hand-built SPSs for the branches vvenc never writes (#974): general_constraints_info with
//! additional and reserved bits, 4:2:2 / 4:4:4 / 4:0:0, subpictures (explicit and same-size
//! layouts, ids), sublayer levels and sub-profiles, long-term and two-list RPLs, LADF, virtual
//! boundaries, scaling-list flags, HRD with NAL/VCL/DU parameters, an interlaced VUI, the range
//! extension and extension data.
//!
//! `tests/fixtures/sps_synthetic.trace` is FFmpeg 9.1's `trace_headers` of each SPS in a
//! one-picture stream (the SPS, a PPS and an IDR slice header that fit it; FFmpeg's parser
//! drops access units whose headers it cannot read): `VVC_SYNTH_DIR=dir cargo test -p
//! bitvue-vvc --test sps_synthetic_test -- --ignored dump`, then
//! `scripts/vvc_trace_fixture.py --sps-only` per file (`test_data/README.md`).

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::sps::{
    ChromaFormat, ChromaQpTable, DpbParameters, GeneralTimingHrdParameters, LadfParameters,
    OlsTimingHrdSublayer, Profile, RefPicListEntry, RefPicListStruct, SublayerHrdCpb, SubpicLayout,
    Vui,
};
use bitvue_vvc::{parse_sps, Sps};
use common::{base_sps, first_trace_difference, read_trace_fixture, sps_bytes, write_sps, W};

fn st(abs: u32, sign: bool) -> RefPicListEntry {
    RefPicListEntry {
        st_ref_pic_flag: true,
        abs_delta_poc_st: abs,
        strp_entry_sign_flag: sign,
        ..RefPicListEntry::default()
    }
}

/// 4:4:4, CTU 32, 256x128 (8x4 CTUs), GCI with every group set and 8 additional bits (6
/// named, 2 reserved), 3 sublayers with one sublayer level, 2 sub-profiles, per-sublayer DPB, three
/// explicit subpictures that are not independent, with 4-bit ids; palette, ACT, IBC.
pub fn gci_444_subpics() -> Sps {
    let mut s = base_sps();
    s.sps_chroma_format_idc = ChromaFormat::Chroma444;
    s.sps_log2_ctu_size_minus5 = 0;
    s.sps_pic_width_max_in_luma_samples = 256;
    s.sps_pic_height_max_in_luma_samples = 128;
    s.sps_max_sublayers_minus1 = 2;
    let ptl = &mut s.profile_tier_level;
    ptl.general_profile_idc = Profile::Main10444;
    ptl.general_tier_flag = true;
    ptl.general_level_idc = 51;
    let g = &mut ptl.general_constraints_info;
    g.gci_present_flag = true;
    g.gci_intra_only_constraint_flag = false;
    g.gci_one_au_only_constraint_flag = true;
    g.gci_sixteen_minus_max_bitdepth_constraint_idc = 6;
    g.gci_three_minus_max_chroma_format_constraint_idc = 0;
    g.gci_three_minus_max_log2_ctu_size_constraint_idc = 2;
    g.flags = (0..66).map(|i| i % 3 == 1).collect();
    g.gci_num_additional_bits = 8;
    g.num_reserved_bits = 2;
    ptl.ptl_sublayer_level_present_flag = vec![true, false];
    // [0] signalled 32; [1] inferred from [2] = general_level_idc.
    ptl.sublayer_level_idc = vec![32, 51, 51];
    ptl.ptl_num_sub_profiles = 2;
    ptl.general_sub_profile_idc = vec![0xdead_beef, 7];
    s.sps_sublayer_dpb_params_flag = true;
    s.dpb_parameters = vec![
        DpbParameters {
            dpb_max_dec_pic_buffering_minus1: 1,
            dpb_max_num_reorder_pics: 0,
            dpb_max_latency_increase_plus1: 0,
        },
        DpbParameters {
            dpb_max_dec_pic_buffering_minus1: 2,
            dpb_max_num_reorder_pics: 1,
            dpb_max_latency_increase_plus1: 3,
        },
        DpbParameters {
            dpb_max_dec_pic_buffering_minus1: 5,
            dpb_max_num_reorder_pics: 4,
            dpb_max_latency_increase_plus1: 0,
        },
    ];
    s.sps_subpic_info_present_flag = true;
    s.sps_num_subpics_minus1 = 2;
    s.sps_independent_subpics_flag = false;
    s.sps_subpic_same_size_flag = false;
    s.subpics = vec![
        SubpicLayout {
            ctu_top_left_x: 0,
            ctu_top_left_y: 0,
            width_minus1: 3,
            height_minus1: 3,
            treated_as_pic_flag: true,
            loop_filter_across_subpic_enabled_flag: false,
        },
        SubpicLayout {
            ctu_top_left_x: 4,
            ctu_top_left_y: 0,
            width_minus1: 3,
            height_minus1: 1,
            treated_as_pic_flag: false,
            loop_filter_across_subpic_enabled_flag: true,
        },
        SubpicLayout {
            ctu_top_left_x: 4,
            ctu_top_left_y: 2,
            width_minus1: 3,
            height_minus1: 1,
            treated_as_pic_flag: true,
            loop_filter_across_subpic_enabled_flag: true,
        },
    ];
    s.sps_subpic_id_len_minus1 = 3;
    s.sps_subpic_id_mapping_explicitly_signalled_flag = true;
    s.sps_subpic_id_mapping_present_flag = true;
    s.sps_subpic_id = vec![9, 3, 15];
    s.sps_joint_cbcr_enabled_flag = true;
    s.sps_same_qp_table_for_chroma_flag = false;
    s.chroma_qp_tables = (0..3)
        .map(|i| ChromaQpTable {
            qp_table_start_minus26: -26 - 12 + i,
            num_points_in_qp_table_minus1: 1,
            delta_qp_in_val_minus1: vec![3, 10],
            delta_qp_diff_val: vec![1, 0],
        })
        .collect();
    s.sps_chroma_horizontal_collocated_flag = true;
    s.sps_chroma_vertical_collocated_flag = true;
    s.sps_cclm_enabled_flag = true;
    s.sps_palette_enabled_flag = true;
    s.sps_act_enabled_flag = true;
    s.sps_min_qp_prime_ts = 8;
    s.sps_ibc_enabled_flag = true;
    s.sps_six_minus_max_num_ibc_merge_cand = 5;
    s.sps_explicit_scaling_list_enabled_flag = true;
    s.sps_scaling_matrix_for_alternative_colour_space_disabled_flag = true;
    s.sps_scaling_matrix_designated_colour_space_flag = true;
    s.dual_tree.qtbtt_dual_tree_intra_flag = true;
    s.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma = 2;
    s.partition.sps_log2_diff_min_qt_min_cb_intra_slice_chroma = 1;
    s.partition.sps_log2_diff_max_bt_min_qt_intra_slice_chroma = 2;
    s.partition.sps_log2_diff_max_tt_min_qt_intra_slice_chroma = 1;
    s.sps_log2_parallel_merge_level_minus2 = 3;
    s
}

/// 4:2:2, 128x128 CTU 32 with 2x2 same-size subpictures (ids not signalled), long-term pictures
/// with LTRPs in the structure and in the header, two RPL lists with weighted prediction, POC
/// MSB cycle, extra PH/SH bits, LADF, virtual boundaries, LFNST + explicit scaling list, MTT.
pub fn yuv422_same_size_ltr() -> Sps {
    let mut s = base_sps();
    s.sps_chroma_format_idc = ChromaFormat::Chroma422;
    s.sps_log2_ctu_size_minus5 = 0;
    s.sps_pic_width_max_in_luma_samples = 128;
    s.sps_pic_height_max_in_luma_samples = 128;
    s.sps_conformance_window_flag = true;
    s.sps_conf_win_left_offset = 1;
    s.sps_conf_win_right_offset = 2;
    s.sps_conf_win_top_offset = 3;
    s.sps_conf_win_bottom_offset = 4;
    s.sps_gdr_enabled_flag = true;
    s.sps_subpic_info_present_flag = true;
    s.sps_num_subpics_minus1 = 3;
    s.sps_independent_subpics_flag = true;
    s.sps_subpic_same_size_flag = true;
    s.subpics = (0..4)
        .map(|i| SubpicLayout {
            ctu_top_left_x: (i % 2) * 2,
            ctu_top_left_y: (i / 2) * 2,
            width_minus1: 1,
            height_minus1: 1,
            treated_as_pic_flag: true,
            loop_filter_across_subpic_enabled_flag: false,
        })
        .collect();
    s.sps_subpic_id_len_minus1 = 1;
    s.sps_subpic_id_mapping_explicitly_signalled_flag = true;
    s.sps_subpic_id_mapping_present_flag = false;
    s.sps_bitdepth_minus8 = 0;
    s.sps_entropy_coding_sync_enabled_flag = true;
    s.sps_log2_max_pic_order_cnt_lsb_minus4 = 12;
    s.sps_poc_msb_cycle_flag = true;
    s.sps_poc_msb_cycle_len_minus1 = 32 - 12 - 5;
    s.sps_num_extra_ph_bytes = 1;
    s.sps_extra_ph_bit_present_flag = vec![true, false, true, false, false, false, false, true];
    s.sps_num_extra_sh_bytes = 2;
    s.sps_extra_sh_bit_present_flag = (0..16).map(|i| i == 0 || i == 15).collect();
    s.sps_log2_min_luma_coding_block_size_minus2 = 1;
    s.partition.sps_partition_constraints_override_enabled_flag = true;
    s.partition.sps_log2_diff_min_qt_min_cb_intra_slice_luma = 1;
    s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = 4;
    s.partition.sps_log2_diff_max_bt_min_qt_intra_slice_luma = 1;
    s.partition.sps_log2_diff_max_tt_min_qt_intra_slice_luma = 1;
    s.partition.sps_log2_diff_min_qt_min_cb_inter_slice = 2;
    s.dual_tree.max_mtt_hierarchy_depth_inter_slice = 1;
    s.partition.sps_log2_diff_max_bt_min_qt_inter_slice = 0;
    s.partition.sps_log2_diff_max_tt_min_qt_inter_slice = 0;
    s.sps_transform_skip_enabled_flag = true;
    s.sps_log2_transform_skip_max_size_minus2 = 3;
    s.sps_bdpcm_enabled_flag = true;
    s.sps_mts_enabled_flag = true;
    s.sps_explicit_mts_intra_enabled_flag = true;
    s.sps_lfnst_enabled_flag = true;
    s.sps_same_qp_table_for_chroma_flag = false;
    s.chroma_qp_tables = (0..2)
        .map(|_| ChromaQpTable {
            qp_table_start_minus26: 36,
            num_points_in_qp_table_minus1: 0,
            delta_qp_in_val_minus1: vec![0],
            delta_qp_diff_val: vec![0],
        })
        .collect();
    s.sps_chroma_horizontal_collocated_flag = true;
    s.sps_chroma_vertical_collocated_flag = true;
    s.alf.alf_enabled_flag = true;
    s.alf.ccalf_enabled_flag = true;
    s.lmcs.lmcs_enabled_flag = true;
    s.sps_weighted_pred_flag = true;
    s.sps_long_term_ref_pics_flag = true;
    s.sps_idr_rpl_present_flag = true;
    s.sps_rpl1_same_as_rpl0_flag = false;
    s.sps_num_ref_pic_lists = [2, 1];
    let lt = |lsb: Option<u32>| RefPicListEntry {
        st_ref_pic_flag: false,
        rpls_poc_lsb_lt: lsb,
        ..RefPicListEntry::default()
    };
    s.ref_pic_list_structs = [
        vec![
            // weighted: AbsDeltaPocSt of a non-first entry is abs_delta_poc_st itself, so 0 has no sign.
            RefPicListStruct {
                num_ref_entries: 3,
                ltrp_in_header_flag: false,
                entries: vec![st(0, true), st(0, false), lt(Some(0xffff))],
            },
            RefPicListStruct {
                num_ref_entries: 2,
                ltrp_in_header_flag: true,
                entries: vec![lt(None), st(5, false)],
            },
        ],
        vec![RefPicListStruct {
            num_ref_entries: 0,
            ltrp_in_header_flag: false,
            entries: vec![],
        }],
    ];
    s.sps_temporal_mvp_enabled_flag = false;
    s.sps_mmvd_enabled_flag = true;
    s.sps_mmvd_fullpel_only_enabled_flag = true;
    s.sps_six_minus_max_num_merge_cand = 4;
    s.sps_gpm_enabled_flag = true;
    s.sps_ladf_enabled_flag = true;
    s.ladf = Some(LadfParameters {
        sps_num_ladf_intervals_minus2: 3,
        sps_ladf_lowest_interval_qp_offset: -63,
        sps_ladf_qp_offset: vec![63, -1, 0, 5],
        sps_ladf_delta_threshold_minus1: vec![0, 1, 100, (2 << 8) - 3],
    });
    s.sps_explicit_scaling_list_enabled_flag = true;
    s.sps_scaling_matrix_for_lfnst_disabled_flag = true;
    s.sps_dep_quant_enabled_flag = true;
    s.sps_virtual_boundaries_enabled_flag = true;
    s.sps_virtual_boundaries_present_flag = true;
    s.sps_virtual_boundary_pos_x_minus1 = vec![0, 7, 14];
    s.sps_virtual_boundary_pos_y_minus1 = vec![14];
    s
}

/// 12-bit 4:2:0 with the range extension and extension data, transform skip, timing HRD with
/// NAL + VCL + DU parameters for two CPBs on every sublayer, and an interlaced VUI with SAR 255
/// and top/bottom chroma locations; temporal MVP + SbTMVP, BDOF/DMVR/PROF control in the PH,
/// affine with AMVR.
pub fn rext12_hrd_vui() -> Sps {
    let mut s = base_sps();
    s.sps_bitdepth_minus8 = 4;
    s.sps_max_sublayers_minus1 = 1;
    s.profile_tier_level.general_profile_idc = Profile::Main12;
    s.profile_tier_level.ptl_sublayer_level_present_flag = vec![false];
    s.profile_tier_level.sublayer_level_idc = vec![16, 16];
    s.dpb_parameters = vec![
        DpbParameters {
            dpb_max_dec_pic_buffering_minus1: 15,
            dpb_max_num_reorder_pics: 15,
            dpb_max_latency_increase_plus1: u32::MAX - 1
        };
        2
    ];
    s.sps_transform_skip_enabled_flag = true;
    s.sps_temporal_mvp_enabled_flag = true;
    s.sps_sbtmvp_enabled_flag = true;
    s.sps_amvr_enabled_flag = true;
    s.sps_bdof_enabled_flag = true;
    s.sps_bdof_control_present_in_ph_flag = true;
    s.sps_smvd_enabled_flag = true;
    s.sps_dmvr_enabled_flag = true;
    s.sps_dmvr_control_present_in_ph_flag = true;
    s.sps_sbt_enabled_flag = true;
    s.sps_affine_enabled_flag = true;
    s.sps_five_minus_max_num_subblock_merge_cand = 4;
    s.sps_6param_affine_enabled_flag = true;
    s.sps_affine_amvr_enabled_flag = true;
    s.sps_affine_prof_enabled_flag = true;
    s.sps_prof_control_present_in_ph_flag = true;
    s.sps_bcw_enabled_flag = true;
    s.sps_ciip_enabled_flag = true;
    s.sps_six_minus_max_num_merge_cand = 0;
    s.sps_gpm_enabled_flag = true;
    s.sps_max_num_merge_cand_minus_max_num_gpm_cand = 4;
    s.sps_isp_enabled_flag = true;
    s.sps_mrl_enabled_flag = true;
    s.sps_mip_enabled_flag = true;
    s.sps_virtual_boundaries_enabled_flag = true;
    s.sps_virtual_boundaries_present_flag = false;
    s.sps_timing_hrd_params_present_flag = true;
    let g = GeneralTimingHrdParameters {
        num_units_in_tick: 1001,
        time_scale: 60000,
        general_nal_hrd_params_present_flag: true,
        general_vcl_hrd_params_present_flag: true,
        general_same_pic_timing_in_all_ols_flag: true,
        general_du_hrd_params_present_flag: true,
        tick_divisor_minus2: 255,
        bit_rate_scale: 15,
        cpb_size_scale: 1,
        cpb_size_du_scale: 2,
        hrd_cpb_cnt_minus1: 1,
    };
    let cpb = |k: u32| SublayerHrdCpb {
        bit_rate_value_minus1: 1000 + k,
        cpb_size_value_minus1: 2000 + k,
        cpb_size_du_value_minus1: 30 + k,
        bit_rate_du_value_minus1: 40 + k,
        cbr_flag: k % 2 == 1,
    };
    s.sps_sublayer_cpb_params_present_flag = true;
    s.ols_timing_hrd_parameters = vec![
        OlsTimingHrdSublayer {
            sublayer: 0,
            fixed_pic_rate_general_flag: false,
            fixed_pic_rate_within_cvs_flag: false,
            elemental_duration_in_tc_minus1: 0,
            low_delay_hrd_flag: false,
            nal: vec![cpb(0), cpb(1)],
            vcl: vec![cpb(2), cpb(3)],
        },
        OlsTimingHrdSublayer {
            sublayer: 1,
            fixed_pic_rate_general_flag: false,
            fixed_pic_rate_within_cvs_flag: true,
            elemental_duration_in_tc_minus1: 2047,
            low_delay_hrd_flag: false,
            nal: vec![cpb(4), cpb(5)],
            vcl: vec![cpb(6), cpb(7)],
        },
    ];
    s.general_timing_hrd_parameters = Some(g);
    s.sps_field_seq_flag = true;
    s.sps_vui_parameters_present_flag = true;
    s.vui = Vui {
        vui_progressive_source_flag: false,
        vui_interlaced_source_flag: true,
        vui_non_packed_constraint_flag: false,
        vui_non_projected_constraint_flag: true,
        vui_aspect_ratio_info_present_flag: true,
        vui_aspect_ratio_constant_flag: false,
        vui_aspect_ratio_idc: 255,
        vui_sar_width: 4,
        vui_sar_height: 3,
        vui_overscan_info_present_flag: true,
        vui_overscan_appropriate_flag: true,
        vui_colour_description_present_flag: false,
        vui_chroma_loc_info_present_flag: true,
        vui_chroma_sample_loc_type_frame: 6,
        vui_chroma_sample_loc_type_top_field: 5,
        vui_chroma_sample_loc_type_bottom_field: 0,
        ..Vui::default()
    };
    // vui_parameters() is 5 + 1 + 8 + 16 + 16 + 2 + 1 + 1 + 5 + 1 = 56 bits; an 8-byte payload
    // leaves a byte for vui_payload_bit_equal_to_one and 7 zero bits.
    s.sps_vui_payload_size_minus1 = 7;
    s.sps_extension_flag = true;
    s.sps_range_extension_flag = true;
    s.sps_extension_7bits = 0x41;
    s.sps_extended_precision_flag = true;
    s.sps_ts_residual_coding_rice_present_in_sh_flag = true;
    s.sps_rrc_rice_extension_flag = false;
    s.sps_persistent_rice_adaptation_enabled_flag = true;
    s.sps_reverse_last_sig_coeff_enabled_flag = true;
    s
}

/// 4:0:0, no PTL/DPB/HRD, CTU 128 and a 16x8 picture (no larger than a CTU: no subpicture
/// sizes are coded), one subpicture, no RPLs.
pub fn mono_no_ptl_tiny() -> Sps {
    let mut s = base_sps();
    s.sps_chroma_format_idc = ChromaFormat::Monochrome;
    s.sps_log2_ctu_size_minus5 = 2;
    s.sps_ptl_dpb_hrd_params_present_flag = false;
    s.profile_tier_level = Default::default();
    s.dpb_parameters = vec![];
    s.sps_pic_width_max_in_luma_samples = 16;
    s.sps_pic_height_max_in_luma_samples = 8;
    s.sps_subpic_info_present_flag = true;
    s.sps_num_subpics_minus1 = 0;
    s.sps_subpic_id_len_minus1 = 15;
    s.sps_bitdepth_minus8 = 8;
    s.sps_same_qp_table_for_chroma_flag = false;
    s.chroma_qp_tables = vec![];
    s.sps_chroma_horizontal_collocated_flag = true;
    s.sps_chroma_vertical_collocated_flag = true;
    s.sps_num_ref_pic_lists = [0, 0];
    s.ref_pic_list_structs = [vec![], vec![]];
    s.sps_max_luma_transform_size_64_flag = true;
    s.sps_six_minus_max_num_merge_cand = 5;
    s.sps_log2_parallel_merge_level_minus2 = 5;
    s.sps_virtual_boundaries_enabled_flag = true;
    s.sps_virtual_boundaries_present_flag = true;
    s.sps_virtual_boundary_pos_x_minus1 = vec![0];
    s.sps_virtual_boundary_pos_y_minus1 = vec![];
    s
}

pub fn synthetic() -> Vec<(&'static str, Sps)> {
    vec![
        ("gci_444_subpics", gci_444_subpics()),
        ("yuv422_same_size_ltr", yuv422_same_size_ltr()),
        ("rext12_hrd_vui", rext12_hrd_vui()),
        ("mono_no_ptl_tiny", mono_no_ptl_tiny()),
    ]
}

/// A PPS without picture partitioning that fits `s` (only for FFmpeg's parser in `dump`).
fn min_pps(s: &Sps) -> Vec<u8> {
    let mut w = W::new();
    w.nal_header(16, 1);
    w.u("pps_pic_parameter_set_id", 6, 0);
    w.u(
        "pps_seq_parameter_set_id",
        4,
        u64::from(s.sps_seq_parameter_set_id),
    );
    w.f("pps_mixed_nalu_types_in_pic_flag", false);
    w.ue(
        "pps_pic_width_in_luma_samples",
        u64::from(s.sps_pic_width_max_in_luma_samples),
    );
    w.ue(
        "pps_pic_height_in_luma_samples",
        u64::from(s.sps_pic_height_max_in_luma_samples),
    );
    w.f("pps_conformance_window_flag", false);
    w.f("pps_scaling_window_explicit_signalling_flag", false);
    w.f("pps_output_flag_present_flag", false);
    w.f("pps_no_pic_partition_flag", true);
    w.f("pps_subpic_id_mapping_present_flag", false);
    w.f("pps_cabac_init_present_flag", false);
    w.ue("pps_num_ref_idx_default_active_minus1[0]", 0);
    w.ue("pps_num_ref_idx_default_active_minus1[1]", 0);
    w.f("pps_rpl1_idx_present_flag", false);
    w.f("pps_weighted_pred_flag", false);
    w.f("pps_weighted_bipred_flag", false);
    w.f("pps_ref_wraparound_enabled_flag", false);
    w.se("pps_init_qp_minus26", 0);
    w.f("pps_cu_qp_delta_enabled_flag", false);
    w.f("pps_chroma_tool_offsets_present_flag", false);
    w.f("pps_deblocking_filter_control_present_flag", false);
    w.f("pps_picture_header_extension_present_flag", false);
    w.f("pps_slice_header_extension_present_flag", false);
    w.f("pps_extension_flag", false);
    w.trailing_bits();
    w.bytes()
}

/// An IDR_N_LP slice with the picture header in the slice header that fits `s` and
/// [`min_pps`], then two bytes of slice data (only for FFmpeg's parser in `dump`).
fn min_idr_slice(s: &Sps) -> Vec<u8> {
    let chroma = s.sps_chroma_format_idc != ChromaFormat::Monochrome;
    let mut w = W::new();
    w.nal_header(8, 1);
    w.f("sh_picture_header_in_slice_header_flag", true);
    w.f("ph_gdr_or_irap_pic_flag", true);
    w.f("ph_non_ref_pic_flag", false);
    w.f("ph_gdr_pic_flag", false);
    w.f("ph_inter_slice_allowed_flag", false);
    w.ue("ph_pic_parameter_set_id", 0);
    w.u(
        "ph_pic_order_cnt_lsb",
        u32::from(s.sps_log2_max_pic_order_cnt_lsb_minus4) + 4,
        0,
    );
    for b in &s.sps_extra_ph_bit_present_flag {
        if *b {
            w.f("ph_extra_bit", false);
        }
    }
    if s.sps_poc_msb_cycle_flag {
        w.f("ph_poc_msb_cycle_present_flag", false);
    }
    if s.lmcs.lmcs_enabled_flag {
        w.f("ph_lmcs_enabled_flag", false);
    }
    if s.sps_explicit_scaling_list_enabled_flag {
        w.f("ph_explicit_scaling_list_enabled_flag", false);
    }
    if s.sps_virtual_boundaries_enabled_flag && !s.sps_virtual_boundaries_present_flag {
        w.f("ph_virtual_boundaries_present_flag", false);
    }
    if s.partition.sps_partition_constraints_override_enabled_flag {
        w.f("ph_partition_constraints_override_flag", false);
    }
    if s.sps_joint_cbcr_enabled_flag {
        w.f("ph_joint_cbcr_sign_flag", false);
    }
    if s.sps_subpic_info_present_flag {
        let id = if s.sps_subpic_id_mapping_present_flag {
            s.sps_subpic_id[0]
        } else {
            0
        };
        w.u(
            "sh_subpic_id",
            u32::from(s.sps_subpic_id_len_minus1) + 1,
            u64::from(id),
        );
    }
    for b in &s.sps_extra_sh_bit_present_flag {
        if *b {
            w.f("sh_extra_bit", false);
        }
    }
    w.f("sh_no_output_of_prior_pics_flag", false);
    if s.alf.alf_enabled_flag {
        w.f("sh_alf_enabled_flag", false);
    }
    if s.sps_idr_rpl_present_flag {
        // ref_pic_lists(): both lists from the SPS, index 0.
        for i in 0..2 {
            let n = u32::from(s.sps_num_ref_pic_lists[i]);
            if i == 0 && n > 0 {
                w.f("rpl_sps_flag[0]", true);
                if n > 1 {
                    w.u("rpl_idx[0]", common::ceil_log2(n), 0);
                }
            }
            let rpl = &s.ref_pic_list_structs[i][0];
            for _ in 0..rpl.num_ltrp_entries() {
                if rpl.ltrp_in_header_flag {
                    w.u(
                        "poc_lsb_lt",
                        u32::from(s.sps_log2_max_pic_order_cnt_lsb_minus4) + 4,
                        0,
                    );
                }
                w.f("delta_poc_msb_cycle_present_flag", false);
            }
        }
    }
    w.se("sh_qp_delta", 0);
    if s.sps_sao_enabled_flag {
        w.f("sh_sao_luma_used_flag", false);
        if chroma {
            w.f("sh_sao_chroma_used_flag", false);
        }
    }
    if s.sps_dep_quant_enabled_flag {
        w.f("sh_dep_quant_used_flag", false);
    }
    if s.sps_sign_data_hiding_enabled_flag {
        w.f("sh_sign_data_hiding_used_flag", false);
    }
    if s.sps_transform_skip_enabled_flag {
        w.f("sh_ts_residual_coding_disabled_flag", false);
    }
    if s.sps_ts_residual_coding_rice_present_in_sh_flag {
        w.u("sh_ts_residual_coding_rice_idx_minus1", 3, 0);
    }
    if s.sps_reverse_last_sig_coeff_enabled_flag {
        w.f("sh_reverse_last_sig_coeff_flag", false);
    }
    if s.sps_entry_point_offsets_present_flag && s.sps_entropy_coding_sync_enabled_flag {
        let rows = s.pic_height_in_ctus();
        if rows > 1 {
            w.ue("sh_entry_offset_len_minus1", 0);
            for _ in 1..rows {
                w.u("sh_entry_point_offset_minus1", 1, 0);
            }
        }
    }
    w.byte_alignment();
    // Slice data: FFmpeg wants more than the rbsp_stop_one_bit after the header.
    w.u("slice_data", 16, 0xa580);
    w.bytes()
}

/// Writes `<name>.266` (the SPS, a PPS and an IDR slice that fit it) to `$VVC_SYNTH_DIR`.
#[test]
#[ignore]
fn dump() {
    let dir = std::env::var("VVC_SYNTH_DIR").expect("VVC_SYNTH_DIR");
    for (name, s) in synthetic() {
        let nals = vec![sps_bytes(&s).0, min_pps(&s), min_idr_slice(&s)];
        std::fs::write(format!("{dir}/{name}.266"), common::annex_b(&nals)).unwrap();
    }
}

/// Every synthetic SPS: our writer's trace equals FFmpeg's, the parse of it rewrites to the
/// same bits, and it parses back to the values it was built from.
#[test]
fn synthetic_sps_match_ffmpeg_and_round_trip() {
    let fixture = read_trace_fixture(include_str!("fixtures/sps_synthetic.trace"));
    let synth = synthetic();
    assert_eq!(fixture.len(), synth.len());
    for (name, s) in &synth {
        let block = fixture
            .iter()
            .find(|b| b.label == *name)
            .unwrap_or_else(|| panic!("{name}"));
        let mut w = W::new();
        write_sps(&mut w, s);
        if let Some(d) = first_trace_difference(&w.log, &block.lines) {
            panic!("{name}: {d}");
        }
        let bytes = w.bytes();
        let parsed = parse_sps(&bytes[2..]).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut again = W::new();
        write_sps(&mut again, &parsed);
        assert_eq!(again.bytes(), bytes, "{name}");
        // Values that only the parser derives or infers.
        assert_eq!(parsed.subpics, s.subpics, "{name}");
        assert_eq!(parsed.dpb_parameters, s.dpb_parameters, "{name}");
        assert_eq!(
            parsed.profile_tier_level.sublayer_level_idc, s.profile_tier_level.sublayer_level_idc,
            "{name}"
        );
        assert_eq!(
            parsed.ref_pic_list_structs, s.ref_pic_list_structs,
            "{name}"
        );
        assert_eq!(
            parsed.sps_num_ref_pic_lists, s.sps_num_ref_pic_lists,
            "{name}"
        );
        assert_eq!(parsed.vui, s.vui, "{name}");
        assert_eq!(
            parsed.profile_tier_level.general_constraints_info,
            s.profile_tier_level.general_constraints_info,
            "{name}"
        );
    }
}

/// Inferred values (7.4.3.4 / 7.4.4.1 / D.8) of the synthetic SPSs.
#[test]
fn synthetic_sps_inferences() {
    let p = |s: &Sps| parse_sps(&sps_bytes(s).1).unwrap();
    // 2x2 same-size subpictures: positions inferred in raster order.
    let s = p(&yuv422_same_size_ltr());
    let pos: Vec<_> = s
        .subpics
        .iter()
        .map(|x| (x.ctu_top_left_x, x.ctu_top_left_y))
        .collect();
    assert_eq!(pos, [(0, 0), (2, 0), (0, 2), (2, 2)]);
    assert!(s.sps_subpic_id.is_empty());
    // 4:2:2: SubWidthC 2, SubHeightC 1.
    assert_eq!(
        (s.display_width(), s.display_height()),
        (128 - 2 * 3, 128 - 7)
    );
    // GCI flags by name.
    let s = p(&gci_444_subpics());
    let gci = &s.profile_tier_level.general_constraints_info;
    assert!(gci.flag("gci_no_trail_constraint_flag"));
    assert!(!gci.flag("gci_no_mixed_nalu_types_in_pic_constraint_flag"));
    assert!(gci.flag("gci_no_extended_precision_processing_constraint_flag"));
    assert!(!gci.flag("no_such_flag"));
    assert_eq!(s.profile_name(), "Main 10 4:4:4");
    assert_eq!(s.tier_name(), "High");
    // One subpicture, no PTL: whole picture, and no sublayer levels.
    let s = p(&mono_no_ptl_tiny());
    assert_eq!(s.subpics.len(), 1);
    assert_eq!(
        (s.subpics[0].width_minus1, s.subpics[0].height_minus1),
        (0, 0)
    );
    assert!(s.profile_tier_level.sublayer_level_idc.is_empty());
    assert_eq!(s.vui, Vui::default());
    // Interlaced VUI: no frame location read, the D.8 default stays.
    let s = p(&rext12_hrd_vui());
    assert_eq!(s.vui.vui_chroma_sample_loc_type_frame, 6);
    assert_eq!(s.bit_depth(), 12);
}
