//! Hand-built pictures for the picture/slice header branches vvenc never writes (#975):
//! picture header NAL units, several rectangular slices per picture (multi-tile slices, a tile
//! split into slices with explicit heights), raster-scan slices, one slice per subpicture with
//! subpicture ids, reference picture lists and weighted prediction in the picture or slice
//! header, QP/SAO/ALF/deblocking in the picture header, GDR with POC MSB, extra bits, virtual
//! boundaries, partition overrides and header extensions.
//!
//! `tests/fixtures/slice_synthetic.trace` is FFmpeg 9.1's `trace_headers` of each stream:
//! `VVC_SYNTH_DIR=dir cargo test -p bitvue-vvc --test slice_synthetic_test -- --ignored dump`,
//! then `scripts/vvc_trace_fixture.py --label` per file (`test_data/README.md`).

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::pps::Pps;
use bitvue_vvc::slice::{
    AlfParams, DeblockingParams, ParameterSets, PhPartition, PictureHeader, PredWeightTable,
    RefPicLists, SliceHeader, SliceType,
};
use bitvue_vvc::sps::{RefPicListEntry, RefPicListStruct, SubpicLayout};
use bitvue_vvc::{
    extract_qp_grid, parse_nal_units, parse_picture_header, parse_pps, parse_slice_header,
    parse_sps, NalUnitType, Sps,
};
use common::hl::{write_ph_nal, write_pps, write_slice_header};
use common::{
    annex_b, base_sps, first_trace_difference, read_trace_fixture, write_sps, TraceLine, W,
};

#[allow(clippy::large_enum_variant)] // test data, a handful per scenario
pub enum Unit {
    Ph(PictureHeader),
    Slice(NalUnitType, SliceHeader),
}

pub struct Scenario {
    pub name: &'static str,
    pub sps: Sps,
    pub pps: Pps,
    pub units: Vec<Unit>,
}

fn st(abs: u32) -> RefPicListEntry {
    RefPicListEntry {
        st_ref_pic_flag: true,
        abs_delta_poc_st: abs,
        ..RefPicListEntry::default()
    }
}

fn rpl(entries: &[u32]) -> RefPicListStruct {
    RefPicListStruct {
        num_ref_entries: entries.len() as u32,
        ltrp_in_header_flag: false,
        entries: entries.iter().map(|a| st(*a)).collect(),
    }
}

/// A partitioned PPS with every `*_info_in_ph_flag` off.
fn partitioned_pps(w: u32, h: u32) -> Pps {
    Pps {
        pps_pic_width_in_luma_samples: w,
        pps_pic_height_in_luma_samples: h,
        pps_no_pic_partition_flag: false,
        pps_log2_ctu_size_minus5: Some(0),
        pps_rect_slice_flag: true,
        pps_single_slice_per_subpic_flag: false,
        ..Pps::default()
    }
}

fn intra_ph() -> PictureHeader {
    PictureHeader {
        ph_gdr_or_irap_pic_flag: true,
        ph_intra_slice_allowed_flag: true,
        ph_pic_output_flag: true,
        ..PictureHeader::default()
    }
}

/// 256x128 CTU 32 (8x4 CTBs) in 3x3 tiles (columns 2,3,3; rows 1,2,1) and six rectangular
/// slices: tile 0; tiles 1-2; tile 3 split into two 1-CTB-row slices; tiles 4-5; tiles 6-8.
/// An IDR picture with a PH NAL unit and a different QP per slice.
pub fn tiles_rect_ph() -> Scenario {
    let mut sps = base_sps();
    sps.sps_log2_ctu_size_minus5 = 0;
    sps.sps_pic_width_max_in_luma_samples = 256;
    sps.sps_pic_height_max_in_luma_samples = 128;
    let mut pps = partitioned_pps(256, 128);
    pps.pps_num_exp_tile_columns_minus1 = 1;
    pps.pps_tile_column_width_minus1 = vec![1, 2];
    pps.pps_num_exp_tile_rows_minus1 = 1;
    pps.pps_tile_row_height_minus1 = vec![0, 1];
    pps.pps_loop_filter_across_tiles_enabled_flag = true;
    pps.pps_num_slices_in_pic_minus1 = 5;
    pps.pps_slice_width_in_tiles_minus1 = vec![0, 1, 0, 0, 1, 2];
    pps.pps_slice_height_in_tiles_minus1 = vec![0, 0, 0, 0, 0, 0];
    pps.pps_num_exp_slices_in_tile = vec![0, 0, 1, 0, 0, 0];
    pps.pps_exp_slice_height_in_ctus_minus1 = vec![vec![], vec![], vec![0], vec![], vec![], vec![]];
    pps.pps_tile_idx_delta_val = vec![0; 6];
    pps.pps_loop_filter_across_slices_enabled_flag = true;
    pps.pps_init_qp_minus26 = 4;
    let ph = PictureHeader {
        ph_pic_order_cnt_lsb: 0,
        ..intra_ph()
    };
    let entries = [0, 1, 0, 0, 1, 2];
    let mut units = vec![Unit::Ph(ph)];
    for (i, n) in entries.iter().enumerate() {
        units.push(Unit::Slice(
            NalUnitType::IdrWRadl,
            SliceHeader {
                sh_slice_address: i as u32,
                sh_qp_delta: i as i32 - 3,
                sh_entry_offset_len_minus1: 0,
                sh_entry_point_offset_minus1: vec![0; *n],
                ..SliceHeader::default()
            },
        ));
    }
    Scenario {
        name: "tiles_rect_ph",
        sps,
        pps,
        units,
    }
}

/// 128x64 CTU 32 in 2x2 tiles of 2x1 CTBs, raster-scan slices (tiles 0-2, tile 3), WPP. A
/// TRAIL picture with a PH NAL unit: a B slice with its own two-entry lists, an active-count
/// override, the collocated picture from list 1 and an explicit weight table, then a P slice
/// with the default active count and weights; chroma QP offsets, deblocking override, CABAC
/// init and dependent quantization.
pub fn raster_slices_pb() -> Scenario {
    let mut sps = base_sps();
    sps.sps_log2_ctu_size_minus5 = 0;
    sps.sps_pic_width_max_in_luma_samples = 128;
    sps.sps_entropy_coding_sync_enabled_flag = true;
    sps.sps_weighted_pred_flag = true;
    sps.sps_weighted_bipred_flag = true;
    sps.sps_temporal_mvp_enabled_flag = true;
    sps.sps_joint_cbcr_enabled_flag = true;
    sps.sps_dep_quant_enabled_flag = true;
    sps.sps_sign_data_hiding_enabled_flag = true;
    sps.sps_transform_skip_enabled_flag = true;
    sps.sps_rpl1_same_as_rpl0_flag = false;
    sps.sps_num_ref_pic_lists = [1, 1];
    sps.ref_pic_list_structs = [vec![rpl(&[0])], vec![rpl(&[0])]];
    sps.sps_same_qp_table_for_chroma_flag = false;
    let t = sps.chroma_qp_tables[0].clone();
    sps.chroma_qp_tables = vec![t.clone(), t.clone(), t];
    let mut pps = partitioned_pps(128, 64);
    pps.pps_tile_column_width_minus1 = vec![1];
    pps.pps_tile_row_height_minus1 = vec![0];
    pps.pps_rect_slice_flag = false;
    pps.pps_cabac_init_present_flag = true;
    pps.pps_num_ref_idx_default_active_minus1 = [1, 0];
    pps.pps_weighted_pred_flag = true;
    pps.pps_weighted_bipred_flag = true;
    pps.pps_init_qp_minus26 = -2;
    pps.pps_chroma_tool_offsets_present_flag = true;
    pps.pps_cb_qp_offset = 2;
    pps.pps_cr_qp_offset = -3;
    pps.pps_joint_cbcr_qp_offset_present_flag = true;
    pps.pps_joint_cbcr_qp_offset_value = 1;
    pps.pps_slice_chroma_qp_offsets_present_flag = true;
    pps.pps_deblocking_filter_control_present_flag = true;
    pps.pps_deblocking_filter_override_enabled_flag = true;
    pps.pps_luma_beta_offset_div2 = 1;
    pps.pps_luma_tc_offset_div2 = -1;
    pps.pps_cb_beta_offset_div2 = 2;
    pps.pps_cb_tc_offset_div2 = 0;
    pps.pps_cr_beta_offset_div2 = -2;
    pps.pps_cr_tc_offset_div2 = 3;
    let ph = PictureHeader {
        ph_inter_slice_allowed_flag: true,
        ph_intra_slice_allowed_flag: true,
        ph_pic_order_cnt_lsb: 9,
        ph_pic_output_flag: true,
        ph_temporal_mvp_enabled_flag: true,
        ph_mvd_l1_zero_flag: true,
        ..PictureHeader::default()
    };
    let lists = RefPicLists {
        lists: [rpl(&[0, 1]), rpl(&[2, 3])],
        ..RefPicLists::default()
    };
    let b = SliceHeader {
        sh_slice_address: 0,
        sh_num_tiles_in_slice_minus1: 2,
        sh_slice_type: SliceType::B,
        ref_pic_lists: Some(lists.clone()),
        sh_num_ref_idx_active_override_flag: true,
        sh_num_ref_idx_active_minus1: [1, 1],
        num_ref_idx_active: [2, 2],
        sh_cabac_init_flag: true,
        sh_collocated_from_l0_flag: false,
        sh_collocated_ref_idx: 1,
        pred_weight_table: Some(PredWeightTable {
            luma_log2_weight_denom: 6,
            delta_chroma_log2_weight_denom: -2,
            num_weights: [2, 2],
            luma_weight_flag: [vec![true, false], vec![false, true]],
            chroma_weight_flag: [vec![false, true], vec![true, false]],
            delta_luma_weight: [vec![-5, 0], vec![0, 127]],
            luma_offset: [vec![3, 0], vec![0, -128]],
            delta_chroma_weight: [vec![[0, 0], [7, -7]], vec![[1, 2], [0, 0]]],
            delta_chroma_offset: [vec![[0, 0], [-512, 508]], vec![[4, -4], [0, 0]]],
        }),
        sh_qp_delta: 5,
        sh_cb_qp_offset: -12 + 10,
        sh_cr_qp_offset: 12 - 9,
        sh_joint_cbcr_qp_offset: -1,
        sh_deblocking_params_present_flag: true,
        deblocking: DeblockingParams {
            disabled_flag: false,
            luma_beta_offset_div2: -12,
            luma_tc_offset_div2: 12,
            cb_beta_offset_div2: 0,
            cb_tc_offset_div2: 1,
            cr_beta_offset_div2: 2,
            cr_tc_offset_div2: 3,
        },
        sh_dep_quant_used_flag: true,
        sh_entry_offset_len_minus1: 3,
        sh_entry_point_offset_minus1: vec![1, 0],
        ..SliceHeader::default()
    };
    let p = SliceHeader {
        sh_slice_address: 3,
        sh_slice_type: SliceType::P,
        ref_pic_lists: Some(lists),
        sh_num_ref_idx_active_override_flag: false,
        num_ref_idx_active: [2, 0],
        sh_collocated_from_l0_flag: true,
        sh_collocated_ref_idx: 0,
        pred_weight_table: Some(PredWeightTable {
            luma_log2_weight_denom: 0,
            delta_chroma_log2_weight_denom: 7,
            num_weights: [2, 0],
            luma_weight_flag: [vec![true, true], vec![]],
            chroma_weight_flag: [vec![false, false], vec![]],
            delta_luma_weight: [vec![1, -1], vec![]],
            luma_offset: [vec![0, 1], vec![]],
            delta_chroma_weight: [vec![[0, 0], [0, 0]], vec![]],
            delta_chroma_offset: [vec![[0, 0], [0, 0]], vec![]],
        }),
        sh_qp_delta: -7,
        sh_sign_data_hiding_used_flag: false,
        sh_ts_residual_coding_disabled_flag: true,
        deblocking: DeblockingParams {
            luma_beta_offset_div2: 1,
            luma_tc_offset_div2: -1,
            cb_beta_offset_div2: 2,
            cb_tc_offset_div2: 0,
            cr_beta_offset_div2: -2,
            cr_tc_offset_div2: 3,
            ..DeblockingParams::default()
        },
        ..SliceHeader::default()
    };
    // FFmpeg's parser drops pictures until the first IRAP: an IDR picture first, one raster
    // slice over the four tiles (an entry point per tile).
    let lead = SliceHeader {
        sh_num_tiles_in_slice_minus1: 3,
        sh_slice_type: SliceType::I,
        deblocking: p.deblocking,
        sh_entry_point_offset_minus1: vec![0; 3],
        ..SliceHeader::default()
    };
    Scenario {
        name: "raster_slices_pb",
        sps,
        pps,
        units: vec![
            Unit::Ph(intra_ph()),
            Unit::Slice(NalUnitType::IdrNLp, lead),
            Unit::Ph(ph),
            Unit::Slice(NalUnitType::TrailNut, b),
            Unit::Slice(NalUnitType::TrailNut, p),
        ],
    }
}

/// 128x64 CTU 32 with two 2x2-CTB subpictures (ids 9 and 5 from the SPS, 4 bits), one slice
/// per subpicture sent in the order 5, 9; reference lists (one from the SPS by `rpl_idx`, one
/// with a long-term entry), weights (`num_l0_weights`), QP, SAO, ALF and deblocking all in
/// the picture header NAL unit.
pub fn subpics_info_in_ph() -> Scenario {
    let mut sps = base_sps();
    sps.sps_log2_ctu_size_minus5 = 0;
    sps.sps_pic_width_max_in_luma_samples = 128;
    sps.sps_subpic_info_present_flag = true;
    sps.sps_num_subpics_minus1 = 1;
    sps.sps_independent_subpics_flag = true;
    sps.subpics = vec![
        SubpicLayout {
            width_minus1: 1,
            height_minus1: 1,
            treated_as_pic_flag: true,
            ..SubpicLayout::default()
        },
        SubpicLayout {
            ctu_top_left_x: 2,
            width_minus1: 1,
            height_minus1: 1,
            treated_as_pic_flag: true,
            ..SubpicLayout::default()
        },
    ];
    sps.sps_subpic_id_len_minus1 = 3;
    sps.sps_subpic_id_mapping_explicitly_signalled_flag = true;
    sps.sps_subpic_id_mapping_present_flag = true;
    sps.sps_subpic_id = vec![9, 5];
    sps.sps_weighted_pred_flag = true;
    sps.sps_temporal_mvp_enabled_flag = true;
    sps.sps_sao_enabled_flag = true;
    sps.alf.alf_enabled_flag = true;
    sps.alf.ccalf_enabled_flag = true;
    sps.sps_long_term_ref_pics_flag = true;
    sps.sps_num_ref_pic_lists = [2, 1];
    sps.sps_rpl1_same_as_rpl0_flag = false;
    sps.ref_pic_list_structs = [vec![rpl(&[0]), rpl(&[0, 1])], vec![rpl(&[1])]];
    let mut pps = partitioned_pps(128, 64);
    pps.pps_tile_column_width_minus1 = vec![1];
    pps.pps_tile_row_height_minus1 = vec![1];
    pps.pps_loop_filter_across_tiles_enabled_flag = false;
    pps.pps_single_slice_per_subpic_flag = true;
    pps.pps_num_slices_in_pic_minus1 = 0;
    pps.pps_weighted_pred_flag = true;
    pps.pps_deblocking_filter_control_present_flag = true;
    pps.pps_deblocking_filter_override_enabled_flag = true;
    pps.pps_dbf_info_in_ph_flag = true;
    pps.pps_rpl_info_in_ph_flag = true;
    pps.pps_sao_info_in_ph_flag = true;
    pps.pps_alf_info_in_ph_flag = true;
    pps.pps_wp_info_in_ph_flag = true;
    pps.pps_qp_delta_info_in_ph_flag = true;
    pps.pps_output_flag_present_flag = true;
    pps.pps_rpl1_idx_present_flag = true;
    let mut lt = rpl(&[0]);
    lt.entries.push(RefPicListEntry {
        st_ref_pic_flag: false,
        ..RefPicListEntry::default()
    });
    lt.num_ref_entries = 2;
    lt.ltrp_in_header_flag = true;
    let lists = RefPicLists {
        rpl_sps_flag: [true, false],
        rpl_idx: [1, 0],
        lists: [rpl(&[0, 1]), lt],
        poc_lsb_lt: [vec![], vec![200]],
        delta_poc_msb_cycle_present_flag: [vec![], vec![true]],
        delta_poc_msb_cycle_lt: [vec![], vec![3]],
    };
    let ph = PictureHeader {
        ph_inter_slice_allowed_flag: true,
        ph_intra_slice_allowed_flag: false,
        ph_pic_order_cnt_lsb: 17,
        ph_pic_output_flag: false,
        alf: AlfParams {
            enabled_flag: true,
            aps_id_luma: vec![3, 7],
            cb_enabled_flag: false,
            cr_enabled_flag: true,
            aps_id_chroma: 5,
            cc_cb_enabled_flag: true,
            cc_cb_aps_id: 2,
            cc_cr_enabled_flag: false,
            cc_cr_aps_id: 0,
        },
        ref_pic_lists: Some(lists),
        ph_temporal_mvp_enabled_flag: true,
        ph_collocated_from_l0_flag: true,
        ph_collocated_ref_idx: 1,
        ph_mvd_l1_zero_flag: false,
        pred_weight_table: Some(PredWeightTable {
            luma_log2_weight_denom: 2,
            delta_chroma_log2_weight_denom: 0,
            num_weights: [1, 0],
            luma_weight_flag: [vec![true], vec![]],
            chroma_weight_flag: [vec![false], vec![]],
            delta_luma_weight: [vec![4], vec![]],
            luma_offset: [vec![-4], vec![]],
            delta_chroma_weight: [vec![[0, 0]], vec![]],
            delta_chroma_offset: [vec![[0, 0]], vec![]],
        }),
        ph_qp_delta: 11,
        ph_sao_luma_enabled_flag: true,
        ph_sao_chroma_enabled_flag: false,
        ph_deblocking_params_present_flag: true,
        deblocking: DeblockingParams {
            disabled_flag: true,
            ..DeblockingParams::default()
        },
        ..PictureHeader::default()
    };
    let slice = |id: u32| {
        Unit::Slice(
            NalUnitType::TrailNut,
            SliceHeader {
                sh_subpic_id: id,
                sh_slice_type: SliceType::P,
                sh_num_ref_idx_active_override_flag: true,
                sh_num_ref_idx_active_minus1: [1, 0],
                num_ref_idx_active: [2, 0],
                sh_collocated_from_l0_flag: true,
                sh_collocated_ref_idx: 1,
                sh_qp_delta: 11,
                sh_sao_luma_used_flag: true,
                // inferred from the picture header
                deblocking: DeblockingParams {
                    disabled_flag: true,
                    ..DeblockingParams::default()
                },
                sh_entry_point_offset_minus1: vec![],
                ..SliceHeader::default()
            },
        )
    };
    // An IDR picture first (FFmpeg's parser drops pictures until the first IRAP).
    let lead_ph = PictureHeader {
        ref_pic_lists: Some(RefPicLists::default()),
        ..intra_ph()
    };
    let lead = |id: u32| {
        Unit::Slice(
            NalUnitType::IdrWRadl,
            SliceHeader {
                sh_subpic_id: id,
                sh_slice_type: SliceType::I,
                ..SliceHeader::default()
            },
        )
    };
    Scenario {
        name: "subpics_info_in_ph",
        sps,
        pps,
        units: vec![
            Unit::Ph(lead_ph),
            lead(9),
            lead(5),
            Unit::Ph(ph),
            slice(5),
            slice(9),
        ],
    }
}

/// A GDR picture whose picture header is in the slice header: POC MSB, extra PH/SH bits,
/// LMCS, explicit scaling list, virtual boundaries and a partition override in the picture
/// header, picture and slice header extension bytes; monochrome 8-bit, no partitioning.
pub fn gdr_ph_in_sh() -> Scenario {
    let mut sps = base_sps();
    sps.sps_chroma_format_idc = bitvue_vvc::sps::ChromaFormat::Monochrome;
    sps.sps_bitdepth_minus8 = 0;
    sps.chroma_qp_tables = vec![];
    sps.sps_same_qp_table_for_chroma_flag = false;
    sps.sps_gdr_enabled_flag = true;
    sps.sps_poc_msb_cycle_flag = true;
    sps.sps_poc_msb_cycle_len_minus1 = 5;
    sps.sps_num_extra_ph_bytes = 1;
    sps.sps_extra_ph_bit_present_flag = vec![true, false, true, false, false, false, false, true];
    sps.sps_num_extra_sh_bytes = 1;
    sps.sps_extra_sh_bit_present_flag = vec![false, true, false, false, false, false, false, false];
    sps.lmcs.lmcs_enabled_flag = true;
    sps.sps_explicit_scaling_list_enabled_flag = true;
    sps.sps_virtual_boundaries_enabled_flag = true;
    sps.partition
        .sps_partition_constraints_override_enabled_flag = true;
    sps.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = 1;
    sps.partition.sps_log2_diff_max_bt_min_qt_intra_slice_luma = 1;
    let pps = Pps {
        pps_pic_width_in_luma_samples: 64,
        pps_pic_height_in_luma_samples: 64,
        pps_cu_qp_delta_enabled_flag: true,
        pps_picture_header_extension_present_flag: true,
        pps_slice_header_extension_present_flag: true,
        ..Pps::default()
    };
    let ph = PictureHeader {
        ph_gdr_or_irap_pic_flag: true,
        ph_gdr_pic_flag: true,
        ph_intra_slice_allowed_flag: true,
        ph_pic_order_cnt_lsb: 255,
        ph_recovery_poc_cnt: 255,
        ph_extra_bit: vec![true, false, true],
        ph_poc_msb_cycle_present_flag: true,
        ph_poc_msb_cycle_val: 63,
        ph_lmcs_enabled_flag: true,
        ph_lmcs_aps_id: 3,
        ph_explicit_scaling_list_enabled_flag: true,
        ph_scaling_list_aps_id: 6,
        ph_virtual_boundaries_present_flag: true,
        ph_virtual_boundary_pos_x_minus1: vec![0, 6],
        ph_virtual_boundary_pos_y_minus1: vec![3],
        ph_pic_output_flag: true,
        ph_partition_constraints_override_flag: true,
        ph_cu_qp_delta_subdiv_intra_slice: 3,
        ph_extension_data_byte: vec![0, 0xff],
        ..PictureHeader::default()
    };
    let mut ph = ph;
    ph.partition.log2_diff_min_qt_min_cb_intra_slice_luma = 2;
    ph.partition.max_mtt_hierarchy_depth_intra_slice_luma = 2;
    ph.partition.log2_diff_max_bt_min_qt_intra_slice_luma = 2;
    ph.partition.log2_diff_max_tt_min_qt_intra_slice_luma = 0;
    let sh = SliceHeader {
        sh_picture_header_in_slice_header_flag: true,
        picture_header: Some(ph),
        sh_extra_bit: vec![true],
        sh_no_output_of_prior_pics_flag: true,
        ref_pic_lists: Some(RefPicLists::default()),
        sh_lmcs_used_flag: true,
        sh_explicit_scaling_list_used_flag: true,
        sh_qp_delta: -26, // SliceQpY 0, the 8-bit minimum
        sh_slice_header_extension_data_byte: vec![0x5a],
        ..SliceHeader::default()
    };
    Scenario {
        name: "gdr_ph_in_sh",
        sps,
        pps,
        units: vec![Unit::Slice(NalUnitType::GdrNut, sh)],
    }
}

/// WPP in a 2x2-tile picture of 128x128 at CTU 32 (tiles of 2x2 CTBs), one raster slice:
/// an entry point at every tile and at the second CTB row of each tile (7.4.8), 7 in all,
/// with 9-bit offsets.
pub fn wpp_tiles() -> Scenario {
    let mut sps = base_sps();
    sps.sps_log2_ctu_size_minus5 = 0;
    sps.sps_pic_width_max_in_luma_samples = 128;
    sps.sps_pic_height_max_in_luma_samples = 128;
    sps.sps_entropy_coding_sync_enabled_flag = true;
    let mut pps = partitioned_pps(128, 128);
    pps.pps_tile_column_width_minus1 = vec![1];
    pps.pps_tile_row_height_minus1 = vec![1];
    pps.pps_rect_slice_flag = false;
    let sh = SliceHeader {
        sh_num_tiles_in_slice_minus1: 3,
        sh_slice_type: SliceType::I,
        sh_entry_offset_len_minus1: 8,
        sh_entry_point_offset_minus1: vec![0, 1, 2, 3, 4, 5, 511],
        ..SliceHeader::default()
    };
    Scenario {
        name: "wpp_tiles",
        sps,
        pps,
        units: vec![Unit::Ph(intra_ph()), Unit::Slice(NalUnitType::IdrNLp, sh)],
    }
}

pub fn scenarios() -> Vec<Scenario> {
    let mut v = vec![
        tiles_rect_ph(),
        raster_slices_pb(),
        subpics_info_in_ph(),
        gdr_ph_in_sh(),
        wpp_tiles(),
    ];
    for sc in &mut v {
        // Without subpicture information the one subpicture is the picture (as parse_sps
        // infers it for the new picture size).
        if !sc.sps.sps_subpic_info_present_flag {
            sc.sps.subpics.clear();
            sc.sps.subpics = vec![sc.sps.subpic(0)];
        }
    }
    v
}

fn scenario(name: &str) -> Scenario {
    scenarios().into_iter().find(|s| s.name == name).unwrap()
}

/// The NAL units of a scenario (with headers, RBSP form) and the writer's trace of each.
/// Slice data: one byte per substream plus a closing byte.
pub fn build(sc: &Scenario) -> (Vec<Vec<u8>>, Vec<Vec<TraceLine>>) {
    let mut nals = Vec::new();
    let mut logs = Vec::new();
    let mut w = W::new();
    write_sps(&mut w, &sc.sps);
    nals.push(w.bytes());
    logs.push(w.log);
    let mut w = W::new();
    write_pps(&mut w, &sc.pps);
    let pps_bytes = w.bytes();
    let pps = parse_pps(&pps_bytes[2..]).unwrap_or_else(|e| panic!("{}: PPS {e}", sc.name));
    nals.push(pps_bytes);
    logs.push(w.log);
    let tiles = pps.tile_layout(&sc.sps);
    let slices = pps.slices(&sc.sps).unwrap();
    let ids = pps.subpic_id_val(&sc.sps);
    let mut ph = None;
    for u in &sc.units {
        let mut w = W::new();
        match u {
            Unit::Ph(h) => {
                write_ph_nal(&mut w, &sc.sps, &sc.pps, h);
                ph = Some(h.clone());
            }
            Unit::Slice(t, s) => {
                w.nal_header(*t as u8, 1);
                let subpic = ids.iter().position(|i| *i == s.sh_subpic_id).unwrap_or(0);
                let n = slices.iter().filter(|l| l.subpic_idx == subpic).count() as u32;
                write_slice_header(
                    &mut w,
                    *t as u8,
                    &sc.sps,
                    &sc.pps,
                    ph.as_ref(),
                    s,
                    n,
                    tiles.num_tiles_in_pic(),
                );
                for _ in 0..=s.sh_entry_point_offset_minus1.len() {
                    w.u("slice_data", 8, 0xa5);
                }
                w.u("slice_data", 8, 0x80);
            }
        }
        nals.push(w.bytes());
        logs.push(w.log);
    }
    (nals, logs)
}

/// Writes `<name>.266` per scenario to `$VVC_SYNTH_DIR`.
#[test]
#[ignore]
fn dump() {
    let dir = std::env::var("VVC_SYNTH_DIR").expect("VVC_SYNTH_DIR");
    for sc in scenarios() {
        let (nals, _) = build(&sc);
        std::fs::write(format!("{dir}/{}.266", sc.name), annex_b(&nals)).unwrap();
    }
}

/// Every header of every scenario: the writer's trace equals FFmpeg's (so the hand-built
/// values are valid H.266 as FFmpeg reads it), and bitvue parses the stream back to the same
/// syntax values and the same bits.
#[test]
fn synthetic_headers_match_ffmpeg_and_round_trip() {
    let fixture = read_trace_fixture(include_str!("fixtures/slice_synthetic.trace"));
    for sc in scenarios() {
        let (nals, logs) = build(&sc);
        let blocks: Vec<_> = fixture.iter().filter(|b| b.label == sc.name).collect();
        assert_eq!(blocks.len(), nals.len(), "{}", sc.name);
        for b in &blocks {
            let log: Vec<_> = logs[b.nal_index]
                .iter()
                .filter(|(_, n, _)| n != "slice_data")
                .cloned()
                .collect();
            if let Some(d) = first_trace_difference(&log, &b.lines) {
                panic!("{} NAL {}: {d}", sc.name, b.nal_index);
            }
        }
        // Parse the stream as the overlay does and write it back.
        let stream = annex_b(&nals);
        let units = parse_nal_units(&stream).unwrap();
        let mut ps = ParameterSets::default();
        let mut ph = None;
        for (i, nal) in units.iter().enumerate() {
            let ctx = format!("{} NAL {i}", sc.name);
            match nal.nal_type() {
                NalUnitType::SpsNut => {
                    let s = parse_sps(&nal.payload).unwrap();
                    ps.sps.insert(s.sps_seq_parameter_set_id, s);
                }
                NalUnitType::PpsNut => {
                    let p = parse_pps(&nal.payload).unwrap();
                    ps.pps.insert(p.pps_pic_parameter_set_id, p);
                }
                NalUnitType::PhNut => {
                    let h = parse_picture_header(&nal.payload, &ps)
                        .unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    let mut w = W::new();
                    write_ph_nal(&mut w, &sc.sps, &sc.pps, &h);
                    assert_eq!(w.bytes(), nals[i], "{ctx}");
                    ph = Some(h);
                }
                t => {
                    let s = parse_slice_header(&nal.payload, t, ph.as_ref(), &ps)
                        .unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    let Unit::Slice(_, want) = &sc.units[i - 2] else {
                        unreachable!()
                    };
                    assert_eq!(s.sh_slice_type, want.sh_slice_type, "{ctx}");
                    assert_eq!(s.sh_qp_delta, want.sh_qp_delta, "{ctx}");
                    assert_eq!(s.ref_pic_lists, want.ref_pic_lists, "{ctx}");
                    assert_eq!(s.pred_weight_table, want.pred_weight_table, "{ctx}");
                    assert_eq!(s.deblocking, want.deblocking, "{ctx}");
                    assert_eq!(s.num_ref_idx_active, want.num_ref_idx_active, "{ctx}");
                    assert_eq!(
                        s.sh_entry_point_offset_minus1, want.sh_entry_point_offset_minus1,
                        "{ctx}"
                    );
                    // Bits: header rewrite equals the NAL unit up to slice_data().
                    let pps = &ps.pps[&0];
                    let tiles = pps.tile_layout(&sc.sps);
                    let ids = pps.subpic_id_val(&sc.sps);
                    let subpic = ids.iter().position(|i| *i == s.sh_subpic_id).unwrap_or(0);
                    let n = pps
                        .slices(&sc.sps)
                        .unwrap()
                        .iter()
                        .filter(|l| l.subpic_idx == subpic)
                        .count() as u32;
                    let mut w = W::new();
                    w.nal_header(t as u8, 1);
                    write_slice_header(
                        &mut w,
                        t as u8,
                        &sc.sps,
                        &sc.pps,
                        ph.as_ref(),
                        &s,
                        n,
                        tiles.num_tiles_in_pic(),
                    );
                    assert_eq!(
                        w.bytes()[2..],
                        nal.payload[..s.slice_data_byte_offset],
                        "{ctx}"
                    );
                }
            }
        }
    }
}

/// The slice headers of the last picture of a scenario, as the overlay reads them (the
/// parameter sets from the start of the stream).
fn parsed_slices(sc: &Scenario) -> Vec<SliceHeader> {
    let (nals, _) = build(sc);
    let stream = annex_b(&nals);
    let units = parse_nal_units(&stream).unwrap();
    let ps = ParameterSets {
        sps: [(0, parse_sps(&units[0].payload).unwrap())].into(),
        pps: [(0, parse_pps(&units[1].payload).unwrap())].into(),
        ..Default::default()
    };
    let start = units
        .iter()
        .rposition(|u| u.nal_type() == NalUnitType::PhNut)
        .unwrap_or(0);
    let pic = bitvue_vvc::overlay_extraction::picture_slices(&units[start..], &ps).unwrap();
    pic.slices.into_iter().map(|(_, s)| s).collect()
}

/// 6.5.1 slice CTBs and 7.4.8 entry points of the rectangular slices: tile 0 (2x1 CTBs);
/// tiles 1-2 (3+3 wide, 1 row); the two CTB rows of tile 3; tiles 4-5; tiles 6-8.
#[test]
fn rect_slice_ctbs_and_entry_points() {
    let s = parsed_slices(&scenario("tiles_rect_ph"));
    let row = |y: u32, x0: u32, x1: u32| (x0..x1).map(move |x| y * 8 + x);
    let want: Vec<Vec<u32>> = vec![
        row(0, 0, 2).collect(),
        row(0, 2, 5).chain(row(0, 5, 8)).collect(),
        row(1, 0, 2).collect(),
        row(2, 0, 2).collect(),
        row(1, 2, 5)
            .chain(row(2, 2, 5))
            .chain(row(1, 5, 8))
            .chain(row(2, 5, 8))
            .collect(),
        row(3, 0, 2)
            .chain(row(3, 2, 5))
            .chain(row(3, 5, 8))
            .collect(),
    ];
    assert_eq!(s.len(), 6);
    for (i, h) in s.iter().enumerate() {
        assert_eq!(h.ctb_addrs(), want[i], "slice {i}");
        assert_eq!(h.num_entry_points, [0, 1, 0, 0, 1, 2][i], "slice {i}");
        assert_eq!(h.slice_qp_y, 30 + i as i32 - 3, "slice {i}");
        assert_eq!(h.sh_slice_type, SliceType::I);
    }
}

/// WPP entry points inside tiles: tile 0's two rows, then tile 1's, and so on.
#[test]
fn wpp_entry_points_per_ctb_row_in_tile() {
    let s = parsed_slices(&scenario("wpp_tiles"));
    assert_eq!(
        s[0].ctb_addrs(),
        vec![0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15]
    );
    assert_eq!(s[0].num_entry_points, 7);
}

/// Raster-scan slices with WPP: tiles 0-2 then tile 3, entry points at each tile (each tile
/// is one CTB row, so WPP adds none).
#[test]
fn raster_slice_ctbs_and_entry_points() {
    let s = parsed_slices(&scenario("raster_slices_pb"));
    assert_eq!(s[0].ctb_addrs(), vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(s[0].num_entry_points, 2);
    assert_eq!(s[1].ctb_addrs(), vec![6, 7]);
    assert_eq!(s[1].num_entry_points, 0);
    assert_eq!(
        (s[0].sh_slice_type, s[1].sh_slice_type),
        (SliceType::B, SliceType::P)
    );
    // P slice: NumRefIdxActive[0] = Min(num_ref_entries 2, default 1 + 1) = 2.
    assert_eq!(s[1].num_ref_idx_active, [2, 0]);
    assert_eq!((s[0].slice_qp_y, s[1].slice_qp_y), (24 + 5, 24 - 7));
}

/// One slice per subpicture, found by `sh_subpic_id`: the slice with id 5 is subpicture 1
/// (right half), sent first; QP and lists from the picture header.
#[test]
fn subpicture_slices() {
    let s = parsed_slices(&scenario("subpics_info_in_ph"));
    assert_eq!(s[0].curr_subpic_idx, 1);
    assert_eq!(s[0].ctb_addrs(), vec![2, 3, 6, 7]);
    assert_eq!(s[1].curr_subpic_idx, 0);
    assert_eq!(s[1].ctb_addrs(), vec![0, 1, 4, 5]);
    for h in &s {
        assert_eq!(h.slice_qp_y, 26 + 11);
        assert!(h.ref_pic_lists.is_none());
        assert!(h.alf.enabled_flag, "inferred from the picture header");
        assert_eq!(h.alf.aps_id_luma, vec![3, 7]);
        assert!(h.deblocking.disabled_flag);
        assert!(h.sh_sao_luma_used_flag && !h.sh_sao_chroma_used_flag);
    }
}

/// The overlay's QP grid of a six-slice picture: each CTB gets its own slice's SliceQpY.
#[test]
fn qp_grid_per_slice() {
    let (nals, _) = build(&scenario("tiles_rect_ph"));
    let units = parse_nal_units(&annex_b(&nals)).unwrap();
    let g = extract_qp_grid(&units, &ParameterSets::default()).unwrap();
    assert_eq!((g.grid_w, g.grid_h), (8, 4));
    #[rustfmt::skip]
    let want: [i16; 32] = [
        27, 27, 28, 28, 28, 28, 28, 28,
        29, 29, 31, 31, 31, 31, 31, 31,
        30, 30, 31, 31, 31, 31, 31, 31,
        32, 32, 32, 32, 32, 32, 32, 32,
    ];
    assert_eq!(g.qp, want);
}

/// The slice header bits the writer produces for `s` in its stream context (`n` slices in the
/// subpicture found from `s.sh_subpic_id`), without NAL header.
fn rewrite_slice(
    t: NalUnitType,
    sps: &Sps,
    pps: &Pps,
    ph: Option<&PictureHeader>,
    s: &SliceHeader,
) -> Vec<u8> {
    let ids = pps.subpic_id_val(sps);
    let subpic = ids.iter().position(|i| *i == s.sh_subpic_id).unwrap_or(0);
    let n = pps
        .slices(sps)
        .unwrap()
        .iter()
        .filter(|l| l.subpic_idx == subpic)
        .count() as u32;
    let mut w = W::new();
    w.nal_header(t as u8, 1);
    write_slice_header(
        &mut w,
        t as u8,
        sps,
        pps,
        ph,
        s,
        n,
        pps.tile_layout(sps).num_tiles_in_pic(),
    );
    w.bytes()[2..].to_vec()
}

/// Every PPS, picture header and slice header of every scenario, cut after every byte: the
/// PPS and PH (which end in rbsp_trailing_bits) are errors whenever a byte is missing; a slice
/// header is an error exactly when the cut leaves no slice_data() byte and parses to the
/// same header otherwise. Never a panic, never a value read past the end.
#[test]
fn truncation_at_every_byte() {
    for sc in scenarios() {
        let (nals, _) = build(&sc);
        let mut ps = ParameterSets::default();
        ps.sps.insert(0, sc.sps.clone());
        let pps = parse_pps(&nals[1][2..]).unwrap();
        for k in 0..nals[1].len() - 2 {
            assert!(
                parse_pps(&nals[1][2..2 + k]).is_err(),
                "{} PPS cut {k}",
                sc.name
            );
        }
        ps.pps.insert(0, pps);
        let mut ph = None;
        for (i, u) in sc.units.iter().enumerate() {
            let rbsp = &nals[i + 2][2..];
            match u {
                Unit::Ph(_) => {
                    for k in 0..rbsp.len() {
                        assert!(
                            parse_picture_header(&rbsp[..k], &ps).is_err(),
                            "{} PH {i} cut {k}",
                            sc.name
                        );
                    }
                    ph = Some(parse_picture_header(rbsp, &ps).unwrap());
                }
                Unit::Slice(t, _) => {
                    let full = parse_slice_header(rbsp, *t, ph.as_ref(), &ps).unwrap();
                    for k in 0..rbsp.len() {
                        let r = parse_slice_header(&rbsp[..k], *t, ph.as_ref(), &ps);
                        if k <= full.slice_data_byte_offset {
                            assert!(r.is_err(), "{} SH {i} cut {k}", sc.name);
                        } else {
                            assert_eq!(r.unwrap(), full, "{} SH {i} cut {k}", sc.name);
                        }
                    }
                }
            }
        }
    }
}

/// Every bit of every PPS, picture header and slice header flipped: never a panic, and
/// whatever parses is what the parser says it is: writing the parsed structure back gives
/// the flipped bits (the PPS and PH in full, the slice header up to slice_data()). The PPS
/// alone, not checked against its SPS yet (`check_with_sps`).
#[test]
fn bit_flips_parse_to_what_they_say() {
    let (mut pps_ok, mut ph_ok, mut sh_ok, mut total) = (0, 0, 0, 0);
    for sc in scenarios() {
        let (nals, _) = build(&sc);
        let mut ps = ParameterSets::default();
        ps.sps.insert(0, sc.sps.clone());
        let pps_rbsp = &nals[1][2..];
        for bit in 0..pps_rbsp.len() * 8 {
            let mut d = pps_rbsp.to_vec();
            d[bit / 8] ^= 0x80 >> (bit % 8);
            total += 1;
            if let Ok(p) = parse_pps(&d) {
                pps_ok += 1;
                // pps_extension_data_flag bits are skipped, as 7.4.3.5 lets decoders do.
                if p.pps_extension_flag {
                    continue;
                }
                let mut w = W::new();
                write_pps(&mut w, &p);
                assert_eq!(w.bytes()[2..], d[..], "{} PPS bit {bit}", sc.name);
            }
        }
        ps.pps.insert(0, parse_pps(pps_rbsp).unwrap());
        let (sps, pps) = (&sc.sps, &ps.pps[&0].clone());
        let mut ph = None;
        for (i, u) in sc.units.iter().enumerate() {
            let rbsp = &nals[i + 2][2..];
            match u {
                Unit::Ph(_) => {
                    for bit in 0..rbsp.len() * 8 {
                        let mut d = rbsp.to_vec();
                        d[bit / 8] ^= 0x80 >> (bit % 8);
                        total += 1;
                        if let Ok(h) = parse_picture_header(&d, &ps) {
                            ph_ok += 1;
                            let mut w = W::new();
                            write_ph_nal(&mut w, sps, pps, &h);
                            assert_eq!(w.bytes()[2..], d[..], "{} PH {i} bit {bit}", sc.name);
                        }
                    }
                    ph = Some(parse_picture_header(rbsp, &ps).unwrap());
                }
                Unit::Slice(t, _) => {
                    let end = parse_slice_header(rbsp, *t, ph.as_ref(), &ps)
                        .unwrap()
                        .slice_data_byte_offset;
                    for bit in 0..end * 8 {
                        let mut d = rbsp.to_vec();
                        d[bit / 8] ^= 0x80 >> (bit % 8);
                        total += 1;
                        if let Ok(s) = parse_slice_header(&d, *t, ph.as_ref(), &ps) {
                            sh_ok += 1;
                            let got = rewrite_slice(*t, sps, pps, ph.as_ref(), &s);
                            assert_eq!(
                                got[..],
                                d[..s.slice_data_byte_offset],
                                "{} SH {i} bit {bit}",
                                sc.name
                            );
                        }
                    }
                }
            }
        }
    }
    // Both outcomes happen: the property is not vacuous.
    assert!(
        pps_ok > 0 && ph_ok > 0 && sh_ok > 0,
        "{pps_ok} {ph_ok} {sh_ok}"
    );
    assert!(pps_ok + ph_ok + sh_ok < total);
}

/// The parameter sets of a scenario (SPS and PPS 0, as parsed).
fn scenario_params(sc: &Scenario) -> ParameterSets {
    let mut w = W::new();
    write_sps(&mut w, &sc.sps);
    let sps = parse_sps(&w.bytes()[2..]).unwrap();
    let mut w = W::new();
    write_pps(&mut w, &sc.pps);
    let pps = parse_pps(&w.bytes()[2..]).unwrap();
    ParameterSets {
        sps: [(0, sps)].into(),
        pps: [(0, pps)].into(),
        ..Default::default()
    }
}

/// `s` written in the context of a scenario's parameter sets and picture header `ph`, with
/// two slice_data() bytes, then parsed.
fn reparse(
    sc: &Scenario,
    t: NalUnitType,
    ph: &PictureHeader,
    s: &SliceHeader,
) -> bitvue_vvc::Result<SliceHeader> {
    let ps = scenario_params(sc);
    // The parsed PPS: it carries the tile layout the writer derives the slice syntax from.
    let mut rbsp = rewrite_slice(t, &sc.sps, &ps.pps[&0], Some(ph), s);
    rbsp.extend([0xa5, 0x80]);
    let mut w = W::new();
    write_ph_nal(&mut w, &sc.sps, &sc.pps, ph);
    let ph = parse_picture_header(&w.bytes()[2..], &ps).unwrap();
    parse_slice_header(&rbsp, t, Some(&ph), &ps)
}

/// Slice header rules no scenario reaches: a P slice in an IDR picture of a single-layer
/// stream (7.4.8: IRAP slices are I slices), reference lists in IDR slices
/// (`sps_idr_rpl_present_flag`), lists signalled in the slice with no list in the SPS
/// (`sps_num_ref_pic_lists` 0), and `sh_explicit_scaling_list_used_flag` read where the
/// picture header NAL unit enables explicit scaling lists.
#[test]
fn irap_slice_type_idr_lists_and_slice_scaling_list_flag() {
    let sc = raster_slices_pb();
    let Unit::Ph(inter_ph) = &sc.units[2] else {
        unreachable!()
    };
    let Unit::Slice(_, lead) = &sc.units[1] else {
        unreachable!()
    };
    let Unit::Slice(_, b) = &sc.units[3] else {
        unreachable!()
    };
    let i = reparse(&sc, NalUnitType::IdrNLp, inter_ph, lead).unwrap();
    assert_eq!(i.sh_slice_type, SliceType::I);
    let p = SliceHeader {
        sh_slice_type: SliceType::P,
        pred_weight_table: Some(PredWeightTable::default()),
        ..lead.clone()
    };
    let e = reparse(&sc, NalUnitType::IdrNLp, inter_ph, &p)
        .unwrap_err()
        .to_string();
    assert!(e.contains("sh_slice_type P in an IRAP picture"), "{e}");

    // IDR slices with their own reference lists.
    let mut idr = raster_slices_pb();
    idr.sps.sps_idr_rpl_present_flag = true;
    let lists = RefPicLists {
        lists: [rpl(&[]), rpl(&[])],
        ..RefPicLists::default()
    };
    let with_lists = SliceHeader {
        ref_pic_lists: Some(lists.clone()),
        ..lead.clone()
    };
    let got = reparse(&idr, NalUnitType::IdrNLp, inter_ph, &with_lists).unwrap();
    assert_eq!(got.ref_pic_lists.map(|l| l.lists), Some(lists.lists));
    let got = reparse(&sc, NalUnitType::IdrNLp, inter_ph, &with_lists).unwrap();
    assert_eq!(got.ref_pic_lists, None, "not read without the SPS flag");

    // No list in the SPS: rpl_sps_flag is not read and is 0; the slice's lists are read.
    let mut none = raster_slices_pb();
    none.sps.sps_num_ref_pic_lists = [0, 0];
    none.sps.ref_pic_list_structs = [vec![], vec![]];
    let got = reparse(&none, NalUnitType::TrailNut, inter_ph, b).unwrap();
    let rl = got.ref_pic_lists.unwrap();
    assert_eq!(rl.rpl_sps_flag, [false, false]);
    assert_eq!(rl.lists, b.ref_pic_lists.as_ref().unwrap().lists);

    // Explicit scaling lists enabled in a picture header NAL unit: the slice says whether it
    // uses them.
    let mut sl = raster_slices_pb();
    sl.sps.sps_explicit_scaling_list_enabled_flag = true;
    let ph = PictureHeader {
        ph_explicit_scaling_list_enabled_flag: true,
        ph_scaling_list_aps_id: 3,
        ..inter_ph.clone()
    };
    for used in [false, true] {
        let s = SliceHeader {
            sh_explicit_scaling_list_used_flag: used,
            ..b.clone()
        };
        let got = reparse(&sl, NalUnitType::TrailNut, &ph, &s).unwrap();
        assert_eq!(got.sh_explicit_scaling_list_used_flag, used);
    }
}

/// `ph_partition_constraints_override_flag` with a dual tree (7.4.3.8): the luma intra
/// `ph_log2_diff_max_bt_min_qt_intra_slice_luma` is bounded by Min(6, CtbLog2SizeY) - MinQtLog2
/// instead of CtbLog2SizeY - MinQtLog2 (CTU 128: 2 instead of 3 here), and the chroma values
/// follow.
#[test]
fn picture_header_partition_override_with_a_dual_tree() {
    let mut sps = base_sps();
    sps.sps_log2_ctu_size_minus5 = 2;
    sps.partition
        .sps_partition_constraints_override_enabled_flag = true;
    let pps = bitvue_vvc::Pps {
        pps_pic_width_in_luma_samples: 64,
        pps_pic_height_in_luma_samples: 64,
        ..bitvue_vvc::Pps::default()
    };
    let read = |sps: &Sps, bt: u32| {
        let ph = PictureHeader {
            ph_partition_constraints_override_flag: true,
            partition: PhPartition {
                log2_diff_min_qt_min_cb_intra_slice_luma: 2,
                max_mtt_hierarchy_depth_intra_slice_luma: 1,
                log2_diff_max_bt_min_qt_intra_slice_luma: bt,
                log2_diff_max_tt_min_qt_intra_slice_luma: 2,
                log2_diff_min_qt_min_cb_intra_slice_chroma: 1,
                max_mtt_hierarchy_depth_intra_slice_chroma: 1,
                log2_diff_max_bt_min_qt_intra_slice_chroma: 3,
                log2_diff_max_tt_min_qt_intra_slice_chroma: 2,
                ..PhPartition::default()
            },
            ..intra_ph()
        };
        let mut ps = ParameterSets::default();
        ps.sps.insert(0, sps.clone());
        ps.pps.insert(0, pps.clone());
        let mut w = W::new();
        write_ph_nal(&mut w, sps, &pps, &ph);
        parse_picture_header(&w.bytes()[2..], &ps).map(|h| (h.partition == ph.partition, h))
    };
    let mut dual = sps.clone();
    dual.dual_tree.qtbtt_dual_tree_intra_flag = true;
    dual.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma = 1;
    assert!(read(&dual, 2).unwrap().0);
    let e = read(&dual, 3).unwrap_err().to_string();
    assert!(
        e.contains("ph_log2_diff_max_bt_min_qt_intra_slice_luma"),
        "{e}"
    );
    // Without the dual tree: bt up to 3, and the chroma values are not read (the SPS's).
    let (_, h) = read(&sps, 3).unwrap();
    assert_eq!(h.partition.log2_diff_max_bt_min_qt_intra_slice_luma, 3);
    assert_eq!(h.partition.max_mtt_hierarchy_depth_intra_slice_chroma, 0);
}

/// Picture header values not present (7.4.3.8): `ph_pic_output_flag` 1, `ph_collocated_from_l0_flag`
/// 1 and the PPS deblocking (disabled here); and the range of `ph_cu_qp_delta_subdiv_intra_slice`,
/// `2 * (CtbLog2SizeY - MinQtLog2SizeIntraY + MaxMttDepthY)`.
#[test]
fn picture_header_inferences_and_qp_delta_subdiv_range() {
    let sps = base_sps();
    let pps = bitvue_vvc::Pps {
        pps_pic_width_in_luma_samples: 64,
        pps_pic_height_in_luma_samples: 64,
        pps_cu_qp_delta_enabled_flag: true,
        pps_deblocking_filter_control_present_flag: true,
        pps_deblocking_filter_disabled_flag: true,
        ..bitvue_vvc::Pps::default()
    };
    let mut ps = ParameterSets::default();
    ps.sps.insert(0, sps.clone());
    ps.pps.insert(0, pps.clone());
    let read = |subdiv: u32| {
        let ph = PictureHeader {
            ph_cu_qp_delta_subdiv_intra_slice: subdiv,
            ..intra_ph()
        };
        let mut w = W::new();
        write_ph_nal(&mut w, &sps, &pps, &ph);
        parse_picture_header(&w.bytes()[2..], &ps)
    };
    let ctb_log2 = u32::from(sps.sps_log2_ctu_size_minus5) + 5;
    let min_cb_log2 = u32::from(sps.sps_log2_min_luma_coding_block_size_minus2) + 2;
    let qt = u32::from(sps.partition.sps_log2_diff_min_qt_min_cb_intra_slice_luma) + min_cb_log2;
    let mtt = u32::from(sps.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma);
    let max = 2 * (ctb_log2 - qt + mtt);
    assert!(
        max != 2 + ctb_log2 - qt + mtt && max > 2,
        "{max}: the bound tells the formulas apart"
    );
    let h = read(max).unwrap();
    assert_eq!(h.ph_cu_qp_delta_subdiv_intra_slice, max);
    assert!(h.ph_pic_output_flag && h.ph_collocated_from_l0_flag);
    assert!(h.deblocking.disabled_flag);
    let e = read(max + 1).unwrap_err().to_string();
    assert!(e.contains("ph_cu_qp_delta_subdiv_intra_slice"), "{e}");
}

/// The picture header partition constraint values of group `g` (0 intra luma, 1 intra chroma,
/// 2 inter): `log2_diff_min_qt_min_cb`, `max_mtt_hierarchy_depth`, `log2_diff_max_bt_min_qt`,
/// `log2_diff_max_tt_min_qt`.
fn ph_partition_group(p: &mut PhPartition, g: usize) -> [&mut u32; 4] {
    match g {
        0 => [
            &mut p.log2_diff_min_qt_min_cb_intra_slice_luma,
            &mut p.max_mtt_hierarchy_depth_intra_slice_luma,
            &mut p.log2_diff_max_bt_min_qt_intra_slice_luma,
            &mut p.log2_diff_max_tt_min_qt_intra_slice_luma,
        ],
        1 => [
            &mut p.log2_diff_min_qt_min_cb_intra_slice_chroma,
            &mut p.max_mtt_hierarchy_depth_intra_slice_chroma,
            &mut p.log2_diff_max_bt_min_qt_intra_slice_chroma,
            &mut p.log2_diff_max_tt_min_qt_intra_slice_chroma,
        ],
        _ => [
            &mut p.log2_diff_min_qt_min_cb_inter_slice,
            &mut p.max_mtt_hierarchy_depth_inter_slice,
            &mut p.log2_diff_max_bt_min_qt_inter_slice,
            &mut p.log2_diff_max_tt_min_qt_inter_slice,
        ],
    }
}

/// `ph_partition_constraints_override_flag` at CTU 128 (CtbLog2SizeY 7, MinCbLog2SizeY 2),
/// where Min(6, CtbLog2SizeY) is not CtbLog2SizeY (7.4.3.8), for each group of a picture
/// allowing intra and inter slices: MinQtLog2 up to 6 (qt 4), the depth up to 10, the TT size
/// up to 6; the BT size up to 7 for inter and for luma without a dual tree, up to 6 for chroma
/// and for luma with a dual tree.
#[test]
fn picture_header_partition_bounds_at_ctu_128() {
    let pps = bitvue_vvc::Pps {
        pps_pic_width_in_luma_samples: 128,
        pps_pic_height_in_luma_samples: 128,
        ..bitvue_vvc::Pps::default()
    };
    let check = |dual: bool, g: usize, field: usize, v: u32, ok: bool, element: &str| {
        let mut sps = base_sps();
        sps.sps_pic_width_max_in_luma_samples = 128;
        sps.sps_pic_height_max_in_luma_samples = 128;
        sps.sps_log2_ctu_size_minus5 = 2;
        sps.sps_log2_min_luma_coding_block_size_minus2 = 0;
        sps.partition
            .sps_partition_constraints_override_enabled_flag = true;
        sps.dual_tree.qtbtt_dual_tree_intra_flag = dual;
        let mut partition = PhPartition::default();
        let f = ph_partition_group(&mut partition, g);
        // A depth of 1 where the BT and TT sizes are under test, 0 otherwise.
        *f[1] = u32::from(field >= 2);
        *ph_partition_group(&mut partition, g)[field] = v;
        let ph = PictureHeader {
            ph_inter_slice_allowed_flag: true,
            ph_intra_slice_allowed_flag: true,
            ph_pic_output_flag: true,
            ph_partition_constraints_override_flag: true,
            partition,
            ..PictureHeader::default()
        };
        let mut ps = ParameterSets::default();
        ps.sps.insert(0, sps.clone());
        ps.pps.insert(0, pps.clone());
        let mut w = W::new();
        write_ph_nal(&mut w, &sps, &pps, &ph);
        match parse_picture_header(&w.bytes()[2..], &ps) {
            Ok(h) => {
                assert!(ok, "{element} {v}: accepted");
                let got = *ph_partition_group(&mut h.partition.clone(), g)[field];
                assert_eq!(got, v, "{element}");
            }
            Err(e) => {
                assert!(!ok, "{element} {v}: rejected: {e}");
                assert!(e.to_string().contains(element), "{element}: {e}");
            }
        }
    };
    // (dual tree, group, kind, BT maximum)
    let cases = [
        (false, 0, "intra_slice_luma", 5),
        (true, 0, "intra_slice_luma", 4),
        (true, 1, "intra_slice_chroma", 4),
        (false, 2, "inter_slice", 5),
        (true, 2, "inter_slice", 5),
    ];
    for (dual, g, kind, bt_max) in cases {
        let names = [
            "log2_diff_min_qt_min_cb",
            "max_mtt_hierarchy_depth",
            "log2_diff_max_bt_min_qt",
            "log2_diff_max_tt_min_qt",
        ];
        for (field, max) in [4, 10, bt_max, 4].into_iter().enumerate() {
            let element = format!("ph_{}_{kind}", names[field]);
            check(dual, g, field, max, true, &element);
            check(dual, g, field, max + 1, false, &element);
        }
    }
}
