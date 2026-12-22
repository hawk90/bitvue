//! VVC Sequence Parameter Set (SPS) parsing.
//!
//! `seq_parameter_set_rbsp()` (ITU-T H.266 7.3.2.4) with `profile_tier_level()` (7.3.3.1),
//! `general_constraints_info()` (7.3.3.2), `dpb_parameters()` (7.3.4), `ref_pic_list_struct()`
//! (7.3.10), the timing/HRD structures (7.3.5) and `vui_payload()` (Annex D), read to the
//! `rbsp_trailing_bits()`; the value ranges are the semantics of 7.4.3.4, 7.4.4 and 7.4.5.

use crate::bitreader::{check_range, BitReader};
use crate::error::{Result, VvcError};
use serde::{Deserialize, Serialize};

// Re-export ChromaFormat from bitvue_engine for backward compatibility
pub use bitvue_engine::ChromaFormat;

/// VVC profile (`general_profile_idc`, H.266 A.3 / Table A.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Main10,
    Main10StillPicture,
    Main10444,
    Main10444StillPicture,
    MultilayerMain10,
    MultilayerMain10StillPicture,
    MultilayerMain10444,
    MultilayerMain10444StillPicture,
    Main12,
    Main12Intra,
    Main12StillPicture,
    Main12444,
    Main12444Intra,
    Main12444StillPicture,
    Main16444,
    Main16444Intra,
    Main16444StillPicture,
    Unknown(u8),
}

impl Profile {
    /// Get the profile IDC value.
    pub fn idc(&self) -> u8 {
        match self {
            Self::Main10 => 1,
            Self::Main12 => 2,
            Self::Main12Intra => 10,
            Self::MultilayerMain10 => 17,
            Self::Main10444 => 33,
            Self::Main12444 => 34,
            Self::Main16444 => 35,
            Self::Main12444Intra => 42,
            Self::Main16444Intra => 43,
            Self::MultilayerMain10444 => 49,
            Self::Main10StillPicture => 65,
            Self::Main12StillPicture => 66,
            Self::MultilayerMain10StillPicture => 81,
            Self::Main10444StillPicture => 97,
            Self::Main12444StillPicture => 98,
            Self::Main16444StillPicture => 99,
            Self::MultilayerMain10444StillPicture => 113,
            Self::Unknown(v) => *v,
        }
    }
}

impl From<u8> for Profile {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Main10,
            2 => Self::Main12,
            10 => Self::Main12Intra,
            17 => Self::MultilayerMain10,
            33 => Self::Main10444,
            34 => Self::Main12444,
            35 => Self::Main16444,
            42 => Self::Main12444Intra,
            43 => Self::Main16444Intra,
            49 => Self::MultilayerMain10444,
            65 => Self::Main10StillPicture,
            66 => Self::Main12StillPicture,
            81 => Self::MultilayerMain10StillPicture,
            97 => Self::Main10444StillPicture,
            98 => Self::Main12444StillPicture,
            99 => Self::Main16444StillPicture,
            113 => Self::MultilayerMain10444StillPicture,
            _ => Self::Unknown(value),
        }
    }
}

/// Names of the one-bit `gci_*_constraint_flag`s in syntax order (H.266 7.3.3.2): the 16 flags
/// before `gci_three_minus_max_log2_ctu_size_constraint_idc`, the 44 after it, then the 6 read
/// only when `gci_num_additional_bits > 5`.
pub const GCI_FLAG_NAMES: [&str; 66] = [
    "gci_no_mixed_nalu_types_in_pic_constraint_flag",
    "gci_no_trail_constraint_flag",
    "gci_no_stsa_constraint_flag",
    "gci_no_rasl_constraint_flag",
    "gci_no_radl_constraint_flag",
    "gci_no_idr_constraint_flag",
    "gci_no_cra_constraint_flag",
    "gci_no_gdr_constraint_flag",
    "gci_no_aps_constraint_flag",
    "gci_no_idr_rpl_constraint_flag",
    "gci_one_tile_per_pic_constraint_flag",
    "gci_pic_header_in_slice_header_constraint_flag",
    "gci_one_slice_per_pic_constraint_flag",
    "gci_no_rectangular_slice_constraint_flag",
    "gci_one_slice_per_subpic_constraint_flag",
    "gci_no_subpic_info_constraint_flag",
    // after gci_three_minus_max_log2_ctu_size_constraint_idc
    "gci_no_partition_constraints_override_constraint_flag",
    "gci_no_mtt_constraint_flag",
    "gci_no_qtbtt_dual_tree_intra_constraint_flag",
    "gci_no_palette_constraint_flag",
    "gci_no_ibc_constraint_flag",
    "gci_no_isp_constraint_flag",
    "gci_no_mrl_constraint_flag",
    "gci_no_mip_constraint_flag",
    "gci_no_cclm_constraint_flag",
    "gci_no_ref_pic_resampling_constraint_flag",
    "gci_no_res_change_in_clvs_constraint_flag",
    "gci_no_weighted_prediction_constraint_flag",
    "gci_no_ref_wraparound_constraint_flag",
    "gci_no_temporal_mvp_constraint_flag",
    "gci_no_sbtmvp_constraint_flag",
    "gci_no_amvr_constraint_flag",
    "gci_no_bdof_constraint_flag",
    "gci_no_smvd_constraint_flag",
    "gci_no_dmvr_constraint_flag",
    "gci_no_mmvd_constraint_flag",
    "gci_no_affine_motion_constraint_flag",
    "gci_no_prof_constraint_flag",
    "gci_no_bcw_constraint_flag",
    "gci_no_ciip_constraint_flag",
    "gci_no_gpm_constraint_flag",
    "gci_no_luma_transform_size_64_constraint_flag",
    "gci_no_transform_skip_constraint_flag",
    "gci_no_bdpcm_constraint_flag",
    "gci_no_mts_constraint_flag",
    "gci_no_lfnst_constraint_flag",
    "gci_no_joint_cbcr_constraint_flag",
    "gci_no_sbt_constraint_flag",
    "gci_no_act_constraint_flag",
    "gci_no_explicit_scaling_list_constraint_flag",
    "gci_no_dep_quant_constraint_flag",
    "gci_no_sign_data_hiding_constraint_flag",
    "gci_no_cu_qp_delta_constraint_flag",
    "gci_no_chroma_qp_offset_constraint_flag",
    "gci_no_sao_constraint_flag",
    "gci_no_alf_constraint_flag",
    "gci_no_ccalf_constraint_flag",
    "gci_no_lmcs_constraint_flag",
    "gci_no_ladf_constraint_flag",
    "gci_no_virtual_boundaries_constraint_flag",
    // gci_num_additional_bits > 5
    "gci_all_rap_pictures_constraint_flag",
    "gci_no_extended_precision_processing_constraint_flag",
    "gci_no_ts_residual_coding_rice_constraint_flag",
    "gci_no_rrc_rice_extension_constraint_flag",
    "gci_no_persistent_rice_adaptation_constraint_flag",
    "gci_no_reverse_last_sig_coeff_constraint_flag",
];

/// `general_constraints_info()` (H.266 7.3.3.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralConstraintsInfo {
    pub gci_present_flag: bool,
    pub gci_intra_only_constraint_flag: bool,
    pub gci_all_layers_independent_constraint_flag: bool,
    pub gci_one_au_only_constraint_flag: bool,
    pub gci_sixteen_minus_max_bitdepth_constraint_idc: u8,
    pub gci_three_minus_max_chroma_format_constraint_idc: u8,
    pub gci_three_minus_max_log2_ctu_size_constraint_idc: u8,
    /// The one-bit constraint flags named by [`GCI_FLAG_NAMES`] (empty when
    /// `gci_present_flag` is 0; the last 6 are 0 when not present).
    pub flags: Vec<bool>,
    pub gci_num_additional_bits: u8,
    /// Number of `gci_reserved_bit`s skipped.
    pub num_reserved_bits: u8,
}

impl GeneralConstraintsInfo {
    /// The constraint flag called `name` (one of [`GCI_FLAG_NAMES`]); 0 when not present.
    pub fn flag(&self, name: &str) -> bool {
        GCI_FLAG_NAMES
            .iter()
            .position(|n| *n == name)
            .and_then(|i| self.flags.get(i).copied())
            .unwrap_or(false)
    }
}

/// Profile, Tier, Level information (`profile_tier_level()`, H.266 7.3.3.1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileTierLevel {
    /// Profile IDC.
    pub general_profile_idc: Profile,
    /// Tier flag (0 = Main, 1 = High).
    pub general_tier_flag: bool,
    /// Level IDC.
    pub general_level_idc: u8,
    /// Frame only constraint flag.
    pub ptl_frame_only_constraint_flag: bool,
    /// Multilayer enabled flag.
    pub ptl_multilayer_enabled_flag: bool,
    /// `general_constraints_info()`.
    pub general_constraints_info: GeneralConstraintsInfo,
    /// `ptl_sublayer_level_present_flag[i]` for sublayers `0..max_sublayers_minus1`.
    pub ptl_sublayer_level_present_flag: Vec<bool>,
    /// `sublayer_level_idc[i]` for sublayers `0..=max_sublayers_minus1`, the absent ones inferred
    /// (7.4.4.1: from the next higher sublayer; the highest is `general_level_idc`).
    pub sublayer_level_idc: Vec<u8>,
    pub ptl_num_sub_profiles: u8,
    pub general_sub_profile_idc: Vec<u32>,
}

impl Default for ProfileTierLevel {
    fn default() -> Self {
        Self {
            general_profile_idc: Profile::Main10,
            general_tier_flag: false,
            general_level_idc: 0,
            ptl_frame_only_constraint_flag: true,
            ptl_multilayer_enabled_flag: false,
            general_constraints_info: GeneralConstraintsInfo::default(),
            ptl_sublayer_level_present_flag: Vec::new(),
            sublayer_level_idc: Vec::new(),
            ptl_num_sub_profiles: 0,
            general_sub_profile_idc: Vec::new(),
        }
    }
}

/// Dual tree configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DualTreeConfig {
    /// Dual tree for intra slices.
    pub qtbtt_dual_tree_intra_flag: bool,
    /// Max MTT depth for intra luma.
    pub max_mtt_hierarchy_depth_intra_slice_luma: u8,
    /// Max MTT depth for intra chroma.
    pub max_mtt_hierarchy_depth_intra_slice_chroma: u8,
    /// Max MTT depth for inter.
    pub max_mtt_hierarchy_depth_inter_slice: u8,
}

/// The block partitioning constraints of the SPS other than the MTT depths (which are in
/// [`DualTreeConfig`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionConstraints {
    pub sps_partition_constraints_override_enabled_flag: bool,
    pub sps_log2_diff_min_qt_min_cb_intra_slice_luma: u8,
    pub sps_log2_diff_max_bt_min_qt_intra_slice_luma: u8,
    pub sps_log2_diff_max_tt_min_qt_intra_slice_luma: u8,
    pub sps_log2_diff_min_qt_min_cb_intra_slice_chroma: u8,
    pub sps_log2_diff_max_bt_min_qt_intra_slice_chroma: u8,
    pub sps_log2_diff_max_tt_min_qt_intra_slice_chroma: u8,
    pub sps_log2_diff_min_qt_min_cb_inter_slice: u8,
    pub sps_log2_diff_max_bt_min_qt_inter_slice: u8,
    pub sps_log2_diff_max_tt_min_qt_inter_slice: u8,
}

/// ALF (Adaptive Loop Filter) configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlfConfig {
    /// ALF enabled.
    pub alf_enabled_flag: bool,
    /// Cross-component ALF for Cb.
    pub ccalf_enabled_flag: bool,
}

/// LMCS (Luma Mapping with Chroma Scaling) configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LmcsConfig {
    /// LMCS enabled.
    pub lmcs_enabled_flag: bool,
}

/// One subpicture's layout in CTUs (`sps_subpic_*[i]`, read or inferred).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubpicLayout {
    pub ctu_top_left_x: u32,
    pub ctu_top_left_y: u32,
    pub width_minus1: u32,
    pub height_minus1: u32,
    pub treated_as_pic_flag: bool,
    pub loop_filter_across_subpic_enabled_flag: bool,
}

/// `dpb_parameters()` (H.266 7.3.4) for one sublayer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DpbParameters {
    pub dpb_max_dec_pic_buffering_minus1: u8,
    pub dpb_max_num_reorder_pics: u8,
    pub dpb_max_latency_increase_plus1: u32,
}

/// One chroma QP mapping table (`sps_qp_table_start_minus26[i]` ...).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChromaQpTable {
    pub qp_table_start_minus26: i32,
    pub num_points_in_qp_table_minus1: u32,
    pub delta_qp_in_val_minus1: Vec<u32>,
    pub delta_qp_diff_val: Vec<u32>,
}

/// One entry of a `ref_pic_list_struct()`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefPicListEntry {
    pub inter_layer_ref_pic_flag: bool,
    /// Short-term entry (`st_ref_pic_flag`, inferred 1 without long-term pictures).
    pub st_ref_pic_flag: bool,
    pub abs_delta_poc_st: u32,
    pub strp_entry_sign_flag: bool,
    /// `rpls_poc_lsb_lt` of a long-term entry signalled in the structure itself.
    pub rpls_poc_lsb_lt: Option<u32>,
    pub ilrp_idx: Option<u32>,
}

/// `ref_pic_list_struct(listIdx, rplsIdx)` (H.266 7.3.10).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefPicListStruct {
    pub num_ref_entries: u32,
    pub ltrp_in_header_flag: bool,
    pub entries: Vec<RefPicListEntry>,
}

impl RefPicListStruct {
    /// `NumLtrpEntries` (7.4.10): entries that are neither inter-layer nor short-term.
    pub fn num_ltrp_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| !e.inter_layer_ref_pic_flag && !e.st_ref_pic_flag)
            .count()
    }
}

/// `general_timing_hrd_parameters()` (H.266 7.3.5.1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralTimingHrdParameters {
    pub num_units_in_tick: u32,
    pub time_scale: u32,
    pub general_nal_hrd_params_present_flag: bool,
    pub general_vcl_hrd_params_present_flag: bool,
    pub general_same_pic_timing_in_all_ols_flag: bool,
    pub general_du_hrd_params_present_flag: bool,
    pub tick_divisor_minus2: u8,
    pub bit_rate_scale: u8,
    pub cpb_size_scale: u8,
    pub cpb_size_du_scale: u8,
    pub hrd_cpb_cnt_minus1: u32,
}

/// `sublayer_hrd_parameters()` (H.266 7.3.5.3), one CPB specification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SublayerHrdCpb {
    pub bit_rate_value_minus1: u32,
    pub cpb_size_value_minus1: u32,
    pub cpb_size_du_value_minus1: u32,
    pub bit_rate_du_value_minus1: u32,
    pub cbr_flag: bool,
}

/// `ols_timing_hrd_parameters()` (H.266 7.3.5.2) for one sublayer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OlsTimingHrdSublayer {
    pub sublayer: u8,
    pub fixed_pic_rate_general_flag: bool,
    pub fixed_pic_rate_within_cvs_flag: bool,
    pub elemental_duration_in_tc_minus1: u32,
    pub low_delay_hrd_flag: bool,
    pub nal: Vec<SublayerHrdCpb>,
    pub vcl: Vec<SublayerHrdCpb>,
}

/// `vui_parameters()` (H.266 Annex D / H.274), absent values as inferred in D.8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vui {
    pub vui_progressive_source_flag: bool,
    pub vui_interlaced_source_flag: bool,
    pub vui_non_packed_constraint_flag: bool,
    pub vui_non_projected_constraint_flag: bool,
    pub vui_aspect_ratio_info_present_flag: bool,
    pub vui_aspect_ratio_constant_flag: bool,
    pub vui_aspect_ratio_idc: u8,
    pub vui_sar_width: u16,
    pub vui_sar_height: u16,
    pub vui_overscan_info_present_flag: bool,
    pub vui_overscan_appropriate_flag: bool,
    pub vui_colour_description_present_flag: bool,
    pub vui_colour_primaries: u8,
    pub vui_transfer_characteristics: u8,
    pub vui_matrix_coeffs: u8,
    pub vui_full_range_flag: bool,
    pub vui_chroma_loc_info_present_flag: bool,
    pub vui_chroma_sample_loc_type_frame: u32,
    pub vui_chroma_sample_loc_type_top_field: u32,
    pub vui_chroma_sample_loc_type_bottom_field: u32,
}

impl Default for Vui {
    fn default() -> Self {
        Self {
            vui_progressive_source_flag: false,
            vui_interlaced_source_flag: false,
            vui_non_packed_constraint_flag: false,
            vui_non_projected_constraint_flag: false,
            vui_aspect_ratio_info_present_flag: false,
            vui_aspect_ratio_constant_flag: false,
            vui_aspect_ratio_idc: 0,
            vui_sar_width: 0,
            vui_sar_height: 0,
            vui_overscan_info_present_flag: false,
            vui_overscan_appropriate_flag: false,
            vui_colour_description_present_flag: false,
            vui_colour_primaries: 2,
            vui_transfer_characteristics: 2,
            vui_matrix_coeffs: 2,
            vui_full_range_flag: false,
            vui_chroma_loc_info_present_flag: false,
            vui_chroma_sample_loc_type_frame: 6,
            vui_chroma_sample_loc_type_top_field: 6,
            vui_chroma_sample_loc_type_bottom_field: 6,
        }
    }
}

/// Luma-adaptive deblocking filter parameters (`sps_ladf_*`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LadfParameters {
    pub sps_num_ladf_intervals_minus2: u8,
    pub sps_ladf_lowest_interval_qp_offset: i32,
    pub sps_ladf_qp_offset: Vec<i32>,
    pub sps_ladf_delta_threshold_minus1: Vec<u32>,
}

/// VVC Sequence Parameter Set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sps {
    /// SPS ID (0-15).
    pub sps_seq_parameter_set_id: u8,
    /// VPS ID.
    pub sps_video_parameter_set_id: u8,
    /// Maximum sub-layers.
    pub sps_max_sublayers_minus1: u8,
    /// Chroma format.
    pub sps_chroma_format_idc: ChromaFormat,
    /// Log2 CTU size.
    pub sps_log2_ctu_size_minus5: u8,
    pub sps_ptl_dpb_hrd_params_present_flag: bool,
    /// Subpictures present.
    pub sps_subpic_info_present_flag: bool,
    /// Number of subpictures.
    pub sps_num_subpics_minus1: u16,
    pub sps_independent_subpics_flag: bool,
    pub sps_subpic_same_size_flag: bool,
    /// Layout of each subpicture (read or inferred; one entry covering the picture without
    /// subpicture information). Empty only in a hand-built [`Sps::default`].
    pub subpics: Vec<SubpicLayout>,
    pub sps_subpic_id_len_minus1: u8,
    pub sps_subpic_id_mapping_explicitly_signalled_flag: bool,
    pub sps_subpic_id_mapping_present_flag: bool,
    pub sps_subpic_id: Vec<u32>,
    /// Picture width in luma samples.
    pub sps_pic_width_max_in_luma_samples: u32,
    /// Picture height in luma samples.
    pub sps_pic_height_max_in_luma_samples: u32,
    /// Conformance window present.
    pub sps_conformance_window_flag: bool,
    /// Conformance window offsets.
    pub sps_conf_win_left_offset: u32,
    pub sps_conf_win_right_offset: u32,
    pub sps_conf_win_top_offset: u32,
    pub sps_conf_win_bottom_offset: u32,
    /// Bit depth.
    pub sps_bitdepth_minus8: u8,
    pub sps_entropy_coding_sync_enabled_flag: bool,
    pub sps_entry_point_offsets_present_flag: bool,
    /// Log2 min luma coding block size.
    pub sps_log2_min_luma_coding_block_size_minus2: u8,
    /// POC MSB cycle present.
    pub sps_poc_msb_cycle_flag: bool,
    pub sps_poc_msb_cycle_len_minus1: u8,
    /// Log2 max POC LSB.
    pub sps_log2_max_pic_order_cnt_lsb_minus4: u8,
    pub sps_num_extra_ph_bytes: u8,
    pub sps_extra_ph_bit_present_flag: Vec<bool>,
    pub sps_num_extra_sh_bytes: u8,
    pub sps_extra_sh_bit_present_flag: Vec<bool>,
    /// Profile, tier, level.
    pub profile_tier_level: ProfileTierLevel,
    pub sps_sublayer_dpb_params_flag: bool,
    /// `dpb_parameters()` per sublayer `0..=sps_max_sublayers_minus1` (the lower ones inferred
    /// equal to the highest when `sps_sublayer_dpb_params_flag` is 0); empty without PTL/DPB/HRD.
    pub dpb_parameters: Vec<DpbParameters>,
    /// GDR enabled.
    pub sps_gdr_enabled_flag: bool,
    /// Reference picture resampling.
    pub sps_ref_pic_resampling_enabled_flag: bool,
    pub sps_res_change_in_clvs_allowed_flag: bool,
    /// Dual tree configuration.
    pub dual_tree: DualTreeConfig,
    /// QT/BT/TT size constraints.
    pub partition: PartitionConstraints,
    pub sps_max_luma_transform_size_64_flag: bool,
    /// ALF configuration.
    pub alf: AlfConfig,
    /// LMCS configuration.
    pub lmcs: LmcsConfig,
    /// Transform skip enabled.
    pub sps_transform_skip_enabled_flag: bool,
    pub sps_log2_transform_skip_max_size_minus2: u8,
    /// BDPCM enabled.
    pub sps_bdpcm_enabled_flag: bool,
    /// MTS intra enabled.
    pub sps_mts_enabled_flag: bool,
    pub sps_explicit_mts_intra_enabled_flag: bool,
    pub sps_explicit_mts_inter_enabled_flag: bool,
    /// LFNST enabled.
    pub sps_lfnst_enabled_flag: bool,
    /// Joint Cb-Cr residual enabled.
    pub sps_joint_cbcr_enabled_flag: bool,
    /// Same QP table for Cb and Cr.
    pub sps_same_qp_table_for_chroma_flag: bool,
    pub chroma_qp_tables: Vec<ChromaQpTable>,
    /// SAO enabled.
    pub sps_sao_enabled_flag: bool,
    /// Deblocking filter control present (not an H.266 SPS element; always false).
    pub sps_deblocking_filter_control_present_flag: bool,
    pub sps_weighted_pred_flag: bool,
    pub sps_weighted_bipred_flag: bool,
    pub sps_long_term_ref_pics_flag: bool,
    pub sps_inter_layer_prediction_enabled_flag: bool,
    pub sps_idr_rpl_present_flag: bool,
    pub sps_rpl1_same_as_rpl0_flag: bool,
    /// `sps_num_ref_pic_lists[i]` (list 1 copied from list 0 when `sps_rpl1_same_as_rpl0_flag`).
    pub sps_num_ref_pic_lists: [u8; 2],
    pub ref_pic_list_structs: [Vec<RefPicListStruct>; 2],
    pub sps_ref_wraparound_enabled_flag: bool,
    /// Temporal MVP enabled.
    pub sps_temporal_mvp_enabled_flag: bool,
    pub sps_sbtmvp_enabled_flag: bool,
    pub sps_amvr_enabled_flag: bool,
    pub sps_bdof_enabled_flag: bool,
    pub sps_bdof_control_present_in_ph_flag: bool,
    pub sps_smvd_enabled_flag: bool,
    pub sps_dmvr_enabled_flag: bool,
    pub sps_dmvr_control_present_in_ph_flag: bool,
    /// MMVD enabled.
    pub sps_mmvd_enabled_flag: bool,
    pub sps_mmvd_fullpel_only_enabled_flag: bool,
    pub sps_six_minus_max_num_merge_cand: u8,
    pub sps_sbt_enabled_flag: bool,
    /// Affine enabled.
    pub sps_affine_enabled_flag: bool,
    pub sps_five_minus_max_num_subblock_merge_cand: u8,
    pub sps_6param_affine_enabled_flag: bool,
    pub sps_affine_amvr_enabled_flag: bool,
    pub sps_affine_prof_enabled_flag: bool,
    pub sps_prof_control_present_in_ph_flag: bool,
    /// BCW (Bi-prediction with CU-level Weights) enabled.
    pub sps_bcw_enabled_flag: bool,
    /// CIIP (Combined Inter-Intra Prediction) enabled.
    pub sps_ciip_enabled_flag: bool,
    /// GPM (Geometric Partition Mode) enabled.
    pub sps_gpm_enabled_flag: bool,
    pub sps_max_num_merge_cand_minus_max_num_gpm_cand: u8,
    pub sps_log2_parallel_merge_level_minus2: u8,
    pub sps_isp_enabled_flag: bool,
    pub sps_mrl_enabled_flag: bool,
    pub sps_mip_enabled_flag: bool,
    pub sps_cclm_enabled_flag: bool,
    pub sps_chroma_horizontal_collocated_flag: bool,
    pub sps_chroma_vertical_collocated_flag: bool,
    pub sps_palette_enabled_flag: bool,
    pub sps_act_enabled_flag: bool,
    pub sps_min_qp_prime_ts: u8,
    /// IBC (Intra Block Copy) enabled.
    pub sps_ibc_enabled_flag: bool,
    pub sps_six_minus_max_num_ibc_merge_cand: u8,
    pub sps_ladf_enabled_flag: bool,
    pub ladf: Option<LadfParameters>,
    pub sps_explicit_scaling_list_enabled_flag: bool,
    pub sps_scaling_matrix_for_lfnst_disabled_flag: bool,
    pub sps_scaling_matrix_for_alternative_colour_space_disabled_flag: bool,
    pub sps_scaling_matrix_designated_colour_space_flag: bool,
    pub sps_dep_quant_enabled_flag: bool,
    pub sps_sign_data_hiding_enabled_flag: bool,
    pub sps_virtual_boundaries_enabled_flag: bool,
    pub sps_virtual_boundaries_present_flag: bool,
    pub sps_virtual_boundary_pos_x_minus1: Vec<u32>,
    pub sps_virtual_boundary_pos_y_minus1: Vec<u32>,
    pub sps_timing_hrd_params_present_flag: bool,
    pub general_timing_hrd_parameters: Option<GeneralTimingHrdParameters>,
    pub sps_sublayer_cpb_params_present_flag: bool,
    pub ols_timing_hrd_parameters: Vec<OlsTimingHrdSublayer>,
    pub sps_field_seq_flag: bool,
    pub sps_vui_parameters_present_flag: bool,
    pub sps_vui_payload_size_minus1: u16,
    /// VUI (the D.8 inferred values without `vui_payload()`).
    pub vui: Vui,
    pub sps_extension_flag: bool,
    pub sps_range_extension_flag: bool,
    pub sps_extension_7bits: u8,
    pub sps_extended_precision_flag: bool,
    pub sps_ts_residual_coding_rice_present_in_sh_flag: bool,
    pub sps_rrc_rice_extension_flag: bool,
    pub sps_persistent_rice_adaptation_enabled_flag: bool,
    pub sps_reverse_last_sig_coeff_enabled_flag: bool,
}

impl Default for Sps {
    fn default() -> Self {
        Self {
            sps_seq_parameter_set_id: 0,
            sps_video_parameter_set_id: 0,
            sps_max_sublayers_minus1: 0,
            sps_chroma_format_idc: ChromaFormat::Chroma420,
            sps_log2_ctu_size_minus5: 2,
            sps_ptl_dpb_hrd_params_present_flag: false,
            sps_subpic_info_present_flag: false,
            sps_num_subpics_minus1: 0,
            sps_independent_subpics_flag: true,
            sps_subpic_same_size_flag: false,
            subpics: Vec::new(),
            sps_subpic_id_len_minus1: 0,
            sps_subpic_id_mapping_explicitly_signalled_flag: false,
            sps_subpic_id_mapping_present_flag: false,
            sps_subpic_id: Vec::new(),
            sps_pic_width_max_in_luma_samples: 0,
            sps_pic_height_max_in_luma_samples: 0,
            sps_conformance_window_flag: false,
            sps_conf_win_left_offset: 0,
            sps_conf_win_right_offset: 0,
            sps_conf_win_top_offset: 0,
            sps_conf_win_bottom_offset: 0,
            sps_bitdepth_minus8: 2, // 10-bit default
            sps_entropy_coding_sync_enabled_flag: false,
            sps_entry_point_offsets_present_flag: false,
            sps_log2_min_luma_coding_block_size_minus2: 0,
            sps_poc_msb_cycle_flag: false,
            sps_poc_msb_cycle_len_minus1: 0,
            sps_log2_max_pic_order_cnt_lsb_minus4: 4,
            sps_num_extra_ph_bytes: 0,
            sps_extra_ph_bit_present_flag: Vec::new(),
            sps_num_extra_sh_bytes: 0,
            sps_extra_sh_bit_present_flag: Vec::new(),
            profile_tier_level: ProfileTierLevel::default(),
            sps_sublayer_dpb_params_flag: false,
            dpb_parameters: Vec::new(),
            sps_gdr_enabled_flag: false,
            sps_ref_pic_resampling_enabled_flag: false,
            sps_res_change_in_clvs_allowed_flag: false,
            dual_tree: DualTreeConfig::default(),
            partition: PartitionConstraints::default(),
            sps_max_luma_transform_size_64_flag: false,
            alf: AlfConfig::default(),
            lmcs: LmcsConfig::default(),
            sps_transform_skip_enabled_flag: false,
            sps_log2_transform_skip_max_size_minus2: 0,
            sps_bdpcm_enabled_flag: false,
            sps_mts_enabled_flag: false,
            sps_explicit_mts_intra_enabled_flag: false,
            sps_explicit_mts_inter_enabled_flag: false,
            sps_lfnst_enabled_flag: false,
            sps_joint_cbcr_enabled_flag: false,
            sps_same_qp_table_for_chroma_flag: true,
            chroma_qp_tables: Vec::new(),
            sps_sao_enabled_flag: true,
            sps_deblocking_filter_control_present_flag: false,
            sps_weighted_pred_flag: false,
            sps_weighted_bipred_flag: false,
            sps_long_term_ref_pics_flag: false,
            sps_inter_layer_prediction_enabled_flag: false,
            sps_idr_rpl_present_flag: false,
            sps_rpl1_same_as_rpl0_flag: false,
            sps_num_ref_pic_lists: [0, 0],
            ref_pic_list_structs: [Vec::new(), Vec::new()],
            sps_ref_wraparound_enabled_flag: false,
            sps_temporal_mvp_enabled_flag: true,
            sps_sbtmvp_enabled_flag: false,
            sps_amvr_enabled_flag: false,
            sps_bdof_enabled_flag: false,
            sps_bdof_control_present_in_ph_flag: false,
            sps_smvd_enabled_flag: false,
            sps_dmvr_enabled_flag: false,
            sps_dmvr_control_present_in_ph_flag: false,
            sps_mmvd_enabled_flag: false,
            sps_mmvd_fullpel_only_enabled_flag: false,
            sps_six_minus_max_num_merge_cand: 0,
            sps_sbt_enabled_flag: false,
            sps_affine_enabled_flag: false,
            sps_five_minus_max_num_subblock_merge_cand: 0,
            sps_6param_affine_enabled_flag: false,
            sps_affine_amvr_enabled_flag: false,
            sps_affine_prof_enabled_flag: false,
            sps_prof_control_present_in_ph_flag: false,
            sps_bcw_enabled_flag: false,
            sps_ciip_enabled_flag: false,
            sps_gpm_enabled_flag: false,
            sps_max_num_merge_cand_minus_max_num_gpm_cand: 0,
            sps_log2_parallel_merge_level_minus2: 0,
            sps_isp_enabled_flag: false,
            sps_mrl_enabled_flag: false,
            sps_mip_enabled_flag: false,
            sps_cclm_enabled_flag: false,
            sps_chroma_horizontal_collocated_flag: true,
            sps_chroma_vertical_collocated_flag: true,
            sps_palette_enabled_flag: false,
            sps_act_enabled_flag: false,
            sps_min_qp_prime_ts: 0,
            sps_ibc_enabled_flag: false,
            sps_six_minus_max_num_ibc_merge_cand: 0,
            sps_ladf_enabled_flag: false,
            ladf: None,
            sps_explicit_scaling_list_enabled_flag: false,
            sps_scaling_matrix_for_lfnst_disabled_flag: false,
            sps_scaling_matrix_for_alternative_colour_space_disabled_flag: false,
            sps_scaling_matrix_designated_colour_space_flag: false,
            sps_dep_quant_enabled_flag: false,
            sps_sign_data_hiding_enabled_flag: false,
            sps_virtual_boundaries_enabled_flag: false,
            sps_virtual_boundaries_present_flag: false,
            sps_virtual_boundary_pos_x_minus1: Vec::new(),
            sps_virtual_boundary_pos_y_minus1: Vec::new(),
            sps_timing_hrd_params_present_flag: false,
            general_timing_hrd_parameters: None,
            sps_sublayer_cpb_params_present_flag: false,
            ols_timing_hrd_parameters: Vec::new(),
            sps_field_seq_flag: false,
            sps_vui_parameters_present_flag: false,
            sps_vui_payload_size_minus1: 0,
            vui: Vui::default(),
            sps_extension_flag: false,
            sps_range_extension_flag: false,
            sps_extension_7bits: 0,
            sps_extended_precision_flag: false,
            sps_ts_residual_coding_rice_present_in_sh_flag: false,
            sps_rrc_rice_extension_flag: false,
            sps_persistent_rice_adaptation_enabled_flag: false,
            sps_reverse_last_sig_coeff_enabled_flag: false,
        }
    }
}

/// `SubWidthC` / `SubHeightC` (H.266 Table 2).
pub fn sub_width_height_c(chroma: ChromaFormat) -> (u32, u32) {
    match chroma {
        ChromaFormat::Chroma420 => (2, 2),
        ChromaFormat::Chroma422 => (2, 1),
        ChromaFormat::Monochrome | ChromaFormat::Chroma444 => (1, 1),
    }
}

/// `Ceil(Log2(x))` for `x >= 1`.
pub(crate) fn ceil_log2(x: u32) -> u32 {
    if x <= 1 {
        0
    } else {
        32 - (x - 1).leading_zeros()
    }
}

impl Sps {
    /// Get bit depth.
    pub fn bit_depth(&self) -> u8 {
        self.sps_bitdepth_minus8 + 8
    }

    /// `QpBdOffset` = 6 * sps_bitdepth_minus8.
    pub fn qp_bd_offset(&self) -> i32 {
        6 * i32::from(self.sps_bitdepth_minus8)
    }

    /// `CtbLog2SizeY`.
    pub fn ctb_log2_size(&self) -> u32 {
        u32::from(self.sps_log2_ctu_size_minus5) + 5
    }

    /// Get CTU size.
    pub fn ctu_size(&self) -> u32 {
        1 << (self.sps_log2_ctu_size_minus5 + 5)
    }

    /// Get min coding block size.
    pub fn min_cb_size(&self) -> u32 {
        1 << (self.sps_log2_min_luma_coding_block_size_minus2 + 2)
    }

    /// `MaxNumMergeCand`.
    pub fn max_num_merge_cand(&self) -> u32 {
        6 - u32::from(self.sps_six_minus_max_num_merge_cand)
    }

    /// Get picture width in CTUs.
    pub fn pic_width_in_ctus(&self) -> u32 {
        let ctu_size = self.ctu_size();
        self.sps_pic_width_max_in_luma_samples.div_ceil(ctu_size)
    }

    /// Get picture height in CTUs.
    pub fn pic_height_in_ctus(&self) -> u32 {
        let ctu_size = self.ctu_size();
        self.sps_pic_height_max_in_luma_samples.div_ceil(ctu_size)
    }

    /// Layout of subpicture `i`; without parsed subpicture information the whole picture.
    pub fn subpic(&self, i: usize) -> SubpicLayout {
        self.subpics.get(i).copied().unwrap_or(SubpicLayout {
            ctu_top_left_x: 0,
            ctu_top_left_y: 0,
            width_minus1: self.pic_width_in_ctus().saturating_sub(1),
            height_minus1: self.pic_height_in_ctus().saturating_sub(1),
            treated_as_pic_flag: true,
            loop_filter_across_subpic_enabled_flag: false,
        })
    }

    /// Get display width (accounting for conformance window).
    pub fn display_width(&self) -> u32 {
        let (sub_width_c, _) = sub_width_height_c(self.sps_chroma_format_idc);
        self.sps_pic_width_max_in_luma_samples.saturating_sub(
            sub_width_c * (self.sps_conf_win_left_offset + self.sps_conf_win_right_offset),
        )
    }

    /// Get display height (accounting for conformance window).
    pub fn display_height(&self) -> u32 {
        let (_, sub_height_c) = sub_width_height_c(self.sps_chroma_format_idc);
        self.sps_pic_height_max_in_luma_samples.saturating_sub(
            sub_height_c * (self.sps_conf_win_top_offset + self.sps_conf_win_bottom_offset),
        )
    }

    /// Get max POC LSB value.
    pub fn max_poc_lsb(&self) -> u32 {
        1 << (self.sps_log2_max_pic_order_cnt_lsb_minus4 + 4)
    }

    /// Check if dual tree is enabled for intra.
    pub fn has_dual_tree_intra(&self) -> bool {
        self.dual_tree.qtbtt_dual_tree_intra_flag
    }

    /// Get profile name.
    pub fn profile_name(&self) -> &'static str {
        match self.profile_tier_level.general_profile_idc {
            Profile::Main10 => "Main 10",
            Profile::Main10StillPicture => "Main 10 Still Picture",
            Profile::Main10444 => "Main 10 4:4:4",
            Profile::Main10444StillPicture => "Main 10 4:4:4 Still Picture",
            Profile::MultilayerMain10 => "Multilayer Main 10",
            Profile::MultilayerMain10StillPicture => "Multilayer Main 10 Still Picture",
            Profile::MultilayerMain10444 => "Multilayer Main 10 4:4:4",
            Profile::MultilayerMain10444StillPicture => "Multilayer Main 10 4:4:4 Still Picture",
            Profile::Main12 => "Main 12",
            Profile::Main12Intra => "Main 12 Intra",
            Profile::Main12StillPicture => "Main 12 Still Picture",
            Profile::Main12444 => "Main 12 4:4:4",
            Profile::Main12444Intra => "Main 12 4:4:4 Intra",
            Profile::Main12444StillPicture => "Main 12 4:4:4 Still Picture",
            Profile::Main16444 => "Main 16 4:4:4",
            Profile::Main16444Intra => "Main 16 4:4:4 Intra",
            Profile::Main16444StillPicture => "Main 16 4:4:4 Still Picture",
            Profile::Unknown(_) => "Unknown",
        }
    }

    /// Get tier name.
    pub fn tier_name(&self) -> &'static str {
        if self.profile_tier_level.general_tier_flag {
            "High"
        } else {
            "Main"
        }
    }

    /// Get level as decimal (e.g., 5.1).
    pub fn level(&self) -> f32 {
        self.profile_tier_level.general_level_idc as f32 / 16.0
    }
}

fn invalid(msg: String) -> VvcError {
    VvcError::InvalidData(msg)
}

/// Upper bound of `sps_pic_{width,height}_max_in_luma_samples`: `Sqrt(MaxLumaPs * 8)` of the
/// highest level (A.4.1, MaxLumaPs 80 216 064), as in FFmpeg's `VVC_MAX_WIDTH`.
pub const MAX_PIC_DIMENSION: u32 = 25332;
/// `MaxDpbSize` (A.4.2) upper bound.
const MAX_DPB_SIZE: u32 = 16;
/// `num_ref_entries` upper bound (7.4.10: MaxDpbSize + 13).
const MAX_REF_ENTRIES: u32 = MAX_DPB_SIZE + 13;
/// Upper bound of `sps_num_subpics_minus1 + 1` (MaxSlicesPerAu of the highest level, A.4.1).
const MAX_SLICES: u32 = 1000;

/// One group of partition constraints of 7.3.2.4 / 7.3.2.8 for a slice type and tree
/// (`kind`: `intra_slice_luma`, `intra_slice_chroma`, `inter_slice`), elements prefixed
/// `prefix` (`sps`, `ph`): `log2_diff_min_qt_min_cb`, `max_mtt_hierarchy_depth` and, with a
/// depth other than 0, `log2_diff_max_bt_min_qt` and `log2_diff_max_tt_min_qt`.
pub(crate) struct QtMtt {
    pub(crate) qt: u32,
    pub(crate) mtt: u32,
    /// The BT and TT values, `None` where not present (depth 0: inferred or inherited).
    pub(crate) bt_tt: Option<(u32, u32)>,
}

/// [`QtMtt`] with the 7.4.3.4 / 7.4.3.8 ranges: `MinQtLog2SizeY` up to `Min(6, CtbLog2SizeY)`,
/// the depth up to `2 * (CtbLog2SizeY - MinCbLog2SizeY)`, the BT size up to `bt_top` and the TT
/// size up to `Min(6, CtbLog2SizeY)`.
pub(crate) fn read_qt_mtt(
    r: &mut BitReader,
    prefix: &str,
    kind: &str,
    ctb_log2: u32,
    min_cb_log2: u32,
    bt_top: u32,
) -> Result<QtMtt> {
    let max_6 = ctb_log2.min(6);
    let qt = r.read_ue_in(
        &format!("{prefix}_log2_diff_min_qt_min_cb_{kind}"),
        0,
        max_6 - min_cb_log2,
    )?;
    let mtt = r.read_ue_in(
        &format!("{prefix}_max_mtt_hierarchy_depth_{kind}"),
        0,
        2 * (ctb_log2 - min_cb_log2),
    )?;
    let bt_tt = if mtt != 0 {
        let min_qt = qt + min_cb_log2;
        let bt = r.read_ue_in(
            &format!("{prefix}_log2_diff_max_bt_min_qt_{kind}"),
            0,
            bt_top - min_qt,
        )?;
        let tt = r.read_ue_in(
            &format!("{prefix}_log2_diff_max_tt_min_qt_{kind}"),
            0,
            max_6 - min_qt,
        )?;
        Some((bt, tt))
    } else {
        None
    };
    Ok(QtMtt { qt, mtt, bt_tt })
}

impl QtMtt {
    /// Stores the values read through `to` into `qt`, `mtt`, `bt` and `tt`; BT and TT only
    /// where present (the others keep their inferred or inherited value).
    pub(crate) fn store<T>(self, to: impl Fn(u32) -> T, [qt, mtt, bt, tt]: [&mut T; 4]) {
        *qt = to(self.qt);
        *mtt = to(self.mtt);
        if let Some((b, t)) = self.bt_tt {
            *bt = to(b);
            *tt = to(t);
        }
    }
}

/// The block partitioning constraints of the SPS (7.3.2.4, `sps_partition_constraints_override_enabled_flag`
/// ... `sps_log2_diff_max_tt_min_qt_inter_slice`, ranges 7.4.3.4).
fn parse_partition_constraints(
    r: &mut BitReader,
    sps: &mut Sps,
    ctb_log2: u32,
    min_cb_log2: u32,
    chroma_present: bool,
) -> Result<()> {
    let max_6 = ctb_log2.min(6);
    let p = &mut sps.partition;
    let dt = &mut sps.dual_tree;
    p.sps_partition_constraints_override_enabled_flag = r.read_bit()?;
    let u8_of = |v: u32| v as u8;
    read_qt_mtt(
        r,
        "sps",
        "intra_slice_luma",
        ctb_log2,
        min_cb_log2,
        ctb_log2,
    )?
    .store(
        u8_of,
        [
            &mut p.sps_log2_diff_min_qt_min_cb_intra_slice_luma,
            &mut dt.max_mtt_hierarchy_depth_intra_slice_luma,
            &mut p.sps_log2_diff_max_bt_min_qt_intra_slice_luma,
            &mut p.sps_log2_diff_max_tt_min_qt_intra_slice_luma,
        ],
    );
    if chroma_present {
        dt.qtbtt_dual_tree_intra_flag = r.read_bit()?;
    }
    if dt.qtbtt_dual_tree_intra_flag {
        read_qt_mtt(r, "sps", "intra_slice_chroma", ctb_log2, min_cb_log2, max_6)?.store(
            u8_of,
            [
                &mut p.sps_log2_diff_min_qt_min_cb_intra_slice_chroma,
                &mut dt.max_mtt_hierarchy_depth_intra_slice_chroma,
                &mut p.sps_log2_diff_max_bt_min_qt_intra_slice_chroma,
                &mut p.sps_log2_diff_max_tt_min_qt_intra_slice_chroma,
            ],
        );
    }
    read_qt_mtt(r, "sps", "inter_slice", ctb_log2, min_cb_log2, ctb_log2)?.store(
        u8_of,
        [
            &mut p.sps_log2_diff_min_qt_min_cb_inter_slice,
            &mut dt.max_mtt_hierarchy_depth_inter_slice,
            &mut p.sps_log2_diff_max_bt_min_qt_inter_slice,
            &mut p.sps_log2_diff_max_tt_min_qt_inter_slice,
        ],
    );
    Ok(())
}

/// The inter tools of the SPS (7.3.2.4, `sps_ref_wraparound_enabled_flag` ...
/// `sps_log2_parallel_merge_level_minus2`, ranges 7.4.3.4).
fn parse_inter_tools(r: &mut BitReader, sps: &mut Sps, ctb_log2: u32) -> Result<()> {
    sps.sps_ref_wraparound_enabled_flag = r.read_bit()?;
    sps.sps_temporal_mvp_enabled_flag = r.read_bit()?;
    if sps.sps_temporal_mvp_enabled_flag {
        sps.sps_sbtmvp_enabled_flag = r.read_bit()?;
    }
    sps.sps_amvr_enabled_flag = r.read_bit()?;
    sps.sps_bdof_enabled_flag = r.read_bit()?;
    if sps.sps_bdof_enabled_flag {
        sps.sps_bdof_control_present_in_ph_flag = r.read_bit()?;
    }
    sps.sps_smvd_enabled_flag = r.read_bit()?;
    sps.sps_dmvr_enabled_flag = r.read_bit()?;
    if sps.sps_dmvr_enabled_flag {
        sps.sps_dmvr_control_present_in_ph_flag = r.read_bit()?;
    }
    sps.sps_mmvd_enabled_flag = r.read_bit()?;
    if sps.sps_mmvd_enabled_flag {
        sps.sps_mmvd_fullpel_only_enabled_flag = r.read_bit()?;
    }
    sps.sps_six_minus_max_num_merge_cand =
        r.read_ue_in("sps_six_minus_max_num_merge_cand", 0, 5)? as u8;
    let max_num_merge_cand = sps.max_num_merge_cand();
    sps.sps_sbt_enabled_flag = r.read_bit()?;
    sps.sps_affine_enabled_flag = r.read_bit()?;
    if sps.sps_affine_enabled_flag {
        sps.sps_five_minus_max_num_subblock_merge_cand = r.read_ue_in(
            "sps_five_minus_max_num_subblock_merge_cand",
            0,
            5 - u32::from(sps.sps_sbtmvp_enabled_flag),
        )? as u8;
        sps.sps_6param_affine_enabled_flag = r.read_bit()?;
        if sps.sps_amvr_enabled_flag {
            sps.sps_affine_amvr_enabled_flag = r.read_bit()?;
        }
        sps.sps_affine_prof_enabled_flag = r.read_bit()?;
        if sps.sps_affine_prof_enabled_flag {
            sps.sps_prof_control_present_in_ph_flag = r.read_bit()?;
        }
    }
    sps.sps_bcw_enabled_flag = r.read_bit()?;
    sps.sps_ciip_enabled_flag = r.read_bit()?;
    if max_num_merge_cand >= 2 {
        sps.sps_gpm_enabled_flag = r.read_bit()?;
        if sps.sps_gpm_enabled_flag && max_num_merge_cand >= 3 {
            sps.sps_max_num_merge_cand_minus_max_num_gpm_cand = r.read_ue_in(
                "sps_max_num_merge_cand_minus_max_num_gpm_cand",
                0,
                max_num_merge_cand - 2,
            )? as u8;
        }
    }
    sps.sps_log2_parallel_merge_level_minus2 =
        r.read_ue_in("sps_log2_parallel_merge_level_minus2", 0, ctb_log2 - 2)? as u8;
    Ok(())
}

/// The luma-adaptive deblocking parameters of the SPS (7.3.2.4, `sps_num_ladf_intervals_minus2`
/// ... `sps_ladf_delta_threshold_minus1`).
fn parse_ladf_parameters(r: &mut BitReader, sps_bitdepth_minus8: u8) -> Result<LadfParameters> {
    let mut ladf = LadfParameters {
        sps_num_ladf_intervals_minus2: r.read_bits(2)? as u8,
        sps_ladf_lowest_interval_qp_offset: r.read_se_in(
            "sps_ladf_lowest_interval_qp_offset",
            -63,
            63,
        )?,
        ..LadfParameters::default()
    };
    // FFmpeg's bound 2^(BitDepth + 1) - 3: the loosest reading of 7.4.3.4.
    let threshold_max = (2u32 << (8 + u32::from(sps_bitdepth_minus8))) - 3;
    for _ in 0..=ladf.sps_num_ladf_intervals_minus2 {
        ladf.sps_ladf_qp_offset
            .push(r.read_se_in("sps_ladf_qp_offset", -63, 63)?);
        ladf.sps_ladf_delta_threshold_minus1.push(r.read_ue_in(
            "sps_ladf_delta_threshold_minus1",
            0,
            threshold_max,
        )?);
    }
    Ok(ladf)
}

/// `sps_range_extension()` (7.3.2.22).
fn parse_sps_range_extension(r: &mut BitReader, sps: &mut Sps) -> Result<()> {
    // 7.4.3.4: the range extension is only for BitDepth > 10.
    if sps.sps_bitdepth_minus8 <= 2 {
        return Err(invalid(format!(
            "sps_range_extension_flag is 1 with BitDepth {}",
            sps.bit_depth()
        )));
    }
    sps.sps_extended_precision_flag = r.read_bit()?;
    if sps.sps_transform_skip_enabled_flag {
        sps.sps_ts_residual_coding_rice_present_in_sh_flag = r.read_bit()?;
    }
    sps.sps_rrc_rice_extension_flag = r.read_bit()?;
    sps.sps_persistent_rice_adaptation_enabled_flag = r.read_bit()?;
    sps.sps_reverse_last_sig_coeff_enabled_flag = r.read_bit()?;
    Ok(())
}

/// Parse SPS from RBSP data (the NAL unit payload after the 2-byte header).
pub fn parse_sps(data: &[u8]) -> Result<Sps> {
    let mut r = BitReader::new(data);
    let mut sps = Sps::default();

    sps.sps_seq_parameter_set_id = r.read_bits(4)? as u8;
    sps.sps_video_parameter_set_id = r.read_bits(4)? as u8;
    sps.sps_max_sublayers_minus1 = r.read_u_in("sps_max_sublayers_minus1", 3, 0, 6)? as u8;
    sps.sps_chroma_format_idc = ChromaFormat::from(r.read_bits(2)? as u8);
    // 7.4.3.4: value 3 is reserved.
    sps.sps_log2_ctu_size_minus5 = r.read_u_in("sps_log2_ctu_size_minus5", 2, 0, 2)? as u8;
    let ctb_log2 = sps.ctb_log2_size();
    let ctb_size = 1u32 << ctb_log2;
    let (sub_w, sub_h) = sub_width_height_c(sps.sps_chroma_format_idc);
    let chroma_present = sps.sps_chroma_format_idc != ChromaFormat::Monochrome;

    sps.sps_ptl_dpb_hrd_params_present_flag = r.read_bit()?;
    if sps.sps_ptl_dpb_hrd_params_present_flag {
        sps.profile_tier_level =
            parse_profile_tier_level(&mut r, true, sps.sps_max_sublayers_minus1)?;
    }

    sps.sps_gdr_enabled_flag = r.read_bit()?;
    sps.sps_ref_pic_resampling_enabled_flag = r.read_bit()?;
    if sps.sps_ref_pic_resampling_enabled_flag {
        sps.sps_res_change_in_clvs_allowed_flag = r.read_bit()?;
    }

    sps.sps_pic_width_max_in_luma_samples =
        r.read_ue_in("sps_pic_width_max_in_luma_samples", 1, MAX_PIC_DIMENSION)?;
    sps.sps_pic_height_max_in_luma_samples =
        r.read_ue_in("sps_pic_height_max_in_luma_samples", 1, MAX_PIC_DIMENSION)?;
    let width = sps.sps_pic_width_max_in_luma_samples;
    let height = sps.sps_pic_height_max_in_luma_samples;

    sps.sps_conformance_window_flag = r.read_bit()?;
    if sps.sps_conformance_window_flag {
        sps.sps_conf_win_left_offset = r.read_ue()?;
        sps.sps_conf_win_right_offset = r.read_ue()?;
        sps.sps_conf_win_top_offset = r.read_ue()?;
        sps.sps_conf_win_bottom_offset = r.read_ue()?;
        // 7.4.3.4: SubWidthC * (left + right) < width, SubHeightC * (top + bottom) < height.
        let horizontal = u64::from(sub_w)
            * (u64::from(sps.sps_conf_win_left_offset) + u64::from(sps.sps_conf_win_right_offset));
        let vertical = u64::from(sub_h)
            * (u64::from(sps.sps_conf_win_top_offset) + u64::from(sps.sps_conf_win_bottom_offset));
        if horizontal >= u64::from(width) || vertical >= u64::from(height) {
            return Err(invalid(format!(
                "SPS conformance window ({}, {}, {}, {}) leaves no picture in {width}x{height}",
                sps.sps_conf_win_left_offset,
                sps.sps_conf_win_right_offset,
                sps.sps_conf_win_top_offset,
                sps.sps_conf_win_bottom_offset
            )));
        }
    }

    parse_subpic_info(&mut r, &mut sps, ctb_size)?;

    sps.sps_bitdepth_minus8 = r.read_ue_in("sps_bitdepth_minus8", 0, 8)? as u8;
    let qp_bd_offset = sps.qp_bd_offset();

    sps.sps_entropy_coding_sync_enabled_flag = r.read_bit()?;
    sps.sps_entry_point_offsets_present_flag = r.read_bit()?;
    sps.sps_log2_max_pic_order_cnt_lsb_minus4 =
        r.read_u_in("sps_log2_max_pic_order_cnt_lsb_minus4", 4, 0, 12)? as u8;
    sps.sps_poc_msb_cycle_flag = r.read_bit()?;
    if sps.sps_poc_msb_cycle_flag {
        sps.sps_poc_msb_cycle_len_minus1 = r.read_ue_in(
            "sps_poc_msb_cycle_len_minus1",
            0,
            32 - u32::from(sps.sps_log2_max_pic_order_cnt_lsb_minus4) - 5,
        )? as u8;
    }
    // 7.4.3.4: 0 in this version, decoders shall allow 1 and 2.
    sps.sps_num_extra_ph_bytes = r.read_u_in("sps_num_extra_ph_bytes", 2, 0, 2)? as u8;
    for _ in 0..u32::from(sps.sps_num_extra_ph_bytes) * 8 {
        sps.sps_extra_ph_bit_present_flag.push(r.read_bit()?);
    }
    sps.sps_num_extra_sh_bytes = r.read_u_in("sps_num_extra_sh_bytes", 2, 0, 2)? as u8;
    for _ in 0..u32::from(sps.sps_num_extra_sh_bytes) * 8 {
        sps.sps_extra_sh_bit_present_flag.push(r.read_bit()?);
    }

    if sps.sps_ptl_dpb_hrd_params_present_flag {
        if sps.sps_max_sublayers_minus1 > 0 {
            sps.sps_sublayer_dpb_params_flag = r.read_bit()?;
        }
        sps.dpb_parameters = parse_dpb_parameters(
            &mut r,
            sps.sps_max_sublayers_minus1,
            sps.sps_sublayer_dpb_params_flag,
        )?;
    }

    // Block partitioning (7.4.3.4 ranges).
    sps.sps_log2_min_luma_coding_block_size_minus2 = r.read_ue_in(
        "sps_log2_min_luma_coding_block_size_minus2",
        0,
        (ctb_log2 - 2).min(4),
    )? as u8;
    let min_cb_log2 = u32::from(sps.sps_log2_min_luma_coding_block_size_minus2) + 2;
    // 7.4.3.4: the maximum picture size is a multiple of Max(8, MinCbSizeY).
    let unit = 8u32.max(1 << min_cb_log2);
    if width % unit != 0 || height % unit != 0 {
        return Err(invalid(format!(
            "SPS picture size {width}x{height} is not a multiple of {unit}"
        )));
    }
    parse_partition_constraints(&mut r, &mut sps, ctb_log2, min_cb_log2, chroma_present)?;
    if ctb_size > 32 {
        sps.sps_max_luma_transform_size_64_flag = r.read_bit()?;
    }

    // Transform tools.
    sps.sps_transform_skip_enabled_flag = r.read_bit()?;
    if sps.sps_transform_skip_enabled_flag {
        sps.sps_log2_transform_skip_max_size_minus2 =
            r.read_ue_in("sps_log2_transform_skip_max_size_minus2", 0, 3)? as u8;
        sps.sps_bdpcm_enabled_flag = r.read_bit()?;
    }
    sps.sps_mts_enabled_flag = r.read_bit()?;
    if sps.sps_mts_enabled_flag {
        sps.sps_explicit_mts_intra_enabled_flag = r.read_bit()?;
        sps.sps_explicit_mts_inter_enabled_flag = r.read_bit()?;
    }
    sps.sps_lfnst_enabled_flag = r.read_bit()?;

    if chroma_present {
        sps.sps_joint_cbcr_enabled_flag = r.read_bit()?;
        sps.sps_same_qp_table_for_chroma_flag = r.read_bit()?;
        let num_tables = if sps.sps_same_qp_table_for_chroma_flag {
            1
        } else if sps.sps_joint_cbcr_enabled_flag {
            3
        } else {
            2
        };
        for _ in 0..num_tables {
            sps.chroma_qp_tables
                .push(parse_chroma_qp_table(&mut r, qp_bd_offset)?);
        }
    } else {
        sps.sps_same_qp_table_for_chroma_flag = false;
    }

    sps.sps_sao_enabled_flag = r.read_bit()?;
    sps.alf.alf_enabled_flag = r.read_bit()?;
    if sps.alf.alf_enabled_flag && chroma_present {
        sps.alf.ccalf_enabled_flag = r.read_bit()?;
    }
    sps.lmcs.lmcs_enabled_flag = r.read_bit()?;
    sps.sps_weighted_pred_flag = r.read_bit()?;
    sps.sps_weighted_bipred_flag = r.read_bit()?;
    sps.sps_long_term_ref_pics_flag = r.read_bit()?;
    if sps.sps_video_parameter_set_id > 0 {
        sps.sps_inter_layer_prediction_enabled_flag = r.read_bit()?;
    }
    sps.sps_idr_rpl_present_flag = r.read_bit()?;
    sps.sps_rpl1_same_as_rpl0_flag = r.read_bit()?;
    let num_lists = if sps.sps_rpl1_same_as_rpl0_flag { 1 } else { 2 };
    for list in 0..num_lists {
        let n = r.read_ue_in("sps_num_ref_pic_lists", 0, 64)?;
        sps.sps_num_ref_pic_lists[list] = n as u8;
        let ctx = RplContext::from_sps(&sps);
        for rpls_idx in 0..n {
            let rpl = parse_ref_pic_list_struct(&mut r, rpls_idx, n, &ctx)?;
            sps.ref_pic_list_structs[list].push(rpl);
        }
    }
    if sps.sps_rpl1_same_as_rpl0_flag {
        sps.sps_num_ref_pic_lists[1] = sps.sps_num_ref_pic_lists[0];
        sps.ref_pic_list_structs[1] = sps.ref_pic_list_structs[0].clone();
    }

    parse_inter_tools(&mut r, &mut sps, ctb_log2)?;

    // Intra tools.
    sps.sps_isp_enabled_flag = r.read_bit()?;
    sps.sps_mrl_enabled_flag = r.read_bit()?;
    sps.sps_mip_enabled_flag = r.read_bit()?;
    if chroma_present {
        sps.sps_cclm_enabled_flag = r.read_bit()?;
    }
    if sps.sps_chroma_format_idc == ChromaFormat::Chroma420 {
        sps.sps_chroma_horizontal_collocated_flag = r.read_bit()?;
        sps.sps_chroma_vertical_collocated_flag = r.read_bit()?;
    }
    sps.sps_palette_enabled_flag = r.read_bit()?;
    if sps.sps_chroma_format_idc == ChromaFormat::Chroma444
        && !sps.sps_max_luma_transform_size_64_flag
    {
        sps.sps_act_enabled_flag = r.read_bit()?;
    }
    if sps.sps_transform_skip_enabled_flag || sps.sps_palette_enabled_flag {
        sps.sps_min_qp_prime_ts = r.read_ue_in("sps_min_qp_prime_ts", 0, 8)? as u8;
    }
    sps.sps_ibc_enabled_flag = r.read_bit()?;
    if sps.sps_ibc_enabled_flag {
        sps.sps_six_minus_max_num_ibc_merge_cand =
            r.read_ue_in("sps_six_minus_max_num_ibc_merge_cand", 0, 5)? as u8;
    }
    sps.sps_ladf_enabled_flag = r.read_bit()?;
    if sps.sps_ladf_enabled_flag {
        sps.ladf = Some(parse_ladf_parameters(&mut r, sps.sps_bitdepth_minus8)?);
    }

    sps.sps_explicit_scaling_list_enabled_flag = r.read_bit()?;
    if sps.sps_lfnst_enabled_flag && sps.sps_explicit_scaling_list_enabled_flag {
        sps.sps_scaling_matrix_for_lfnst_disabled_flag = r.read_bit()?;
    }
    if sps.sps_act_enabled_flag && sps.sps_explicit_scaling_list_enabled_flag {
        sps.sps_scaling_matrix_for_alternative_colour_space_disabled_flag = r.read_bit()?;
    }
    if sps.sps_scaling_matrix_for_alternative_colour_space_disabled_flag {
        sps.sps_scaling_matrix_designated_colour_space_flag = r.read_bit()?;
    }
    sps.sps_dep_quant_enabled_flag = r.read_bit()?;
    sps.sps_sign_data_hiding_enabled_flag = r.read_bit()?;

    sps.sps_virtual_boundaries_enabled_flag = r.read_bit()?;
    if sps.sps_virtual_boundaries_enabled_flag {
        sps.sps_virtual_boundaries_present_flag = r.read_bit()?;
        if sps.sps_virtual_boundaries_present_flag {
            // 7.4.3.4: not with resolution change in the CLVS.
            if sps.sps_res_change_in_clvs_allowed_flag {
                return Err(invalid(
                    "sps_virtual_boundaries_present_flag is 1 with sps_res_change_in_clvs_allowed_flag 1"
                        .to_string(),
                ));
            }
            sps.sps_virtual_boundary_pos_x_minus1 = parse_virtual_boundaries(&mut r, "sps", width)?;
            sps.sps_virtual_boundary_pos_y_minus1 =
                parse_virtual_boundaries(&mut r, "sps", height)?;
        }
    }

    if sps.sps_ptl_dpb_hrd_params_present_flag {
        sps.sps_timing_hrd_params_present_flag = r.read_bit()?;
        if sps.sps_timing_hrd_params_present_flag {
            let general = parse_general_timing_hrd_parameters(&mut r)?;
            if sps.sps_max_sublayers_minus1 > 0 {
                sps.sps_sublayer_cpb_params_present_flag = r.read_bit()?;
            }
            let first = if sps.sps_sublayer_cpb_params_present_flag {
                0
            } else {
                sps.sps_max_sublayers_minus1
            };
            sps.ols_timing_hrd_parameters = parse_ols_timing_hrd_parameters(
                &mut r,
                first,
                sps.sps_max_sublayers_minus1,
                &general,
            )?;
            sps.general_timing_hrd_parameters = Some(general);
        }
    }

    sps.sps_field_seq_flag = r.read_bit()?;
    sps.sps_vui_parameters_present_flag = r.read_bit()?;
    if sps.sps_vui_parameters_present_flag {
        sps.sps_vui_payload_size_minus1 =
            r.read_ue_in("sps_vui_payload_size_minus1", 0, 1023)? as u16;
        r.read_zero_bits_to_byte_boundary("sps_vui_alignment_zero_bit")?;
        sps.vui = parse_vui_payload(
            &mut r,
            u32::from(sps.sps_vui_payload_size_minus1) + 1,
            sps.sps_chroma_format_idc,
        )?;
    }

    sps.sps_extension_flag = r.read_bit()?;
    if sps.sps_extension_flag {
        sps.sps_range_extension_flag = r.read_bit()?;
        sps.sps_extension_7bits = r.read_bits(7)? as u8;
        if sps.sps_range_extension_flag {
            parse_sps_range_extension(&mut r, &mut sps)?;
        }
        if sps.sps_extension_7bits != 0 {
            // sps_extension_data_flag: reserved, skipped up to the rbsp_trailing_bits().
            while r.more_rbsp_data_in(data) {
                r.read_bit()?;
            }
        }
    }

    r.expect_rbsp_trailing_bits(data, "SPS")?;
    Ok(sps)
}

/// The subpicture information of the SPS (`sps_subpic_info_present_flag` ... the subpicture
/// ids), with the 7.4.3.4 ranges and inferences.
fn parse_subpic_info(r: &mut BitReader, sps: &mut Sps, ctb_size: u32) -> Result<()> {
    let width = sps.sps_pic_width_max_in_luma_samples;
    let height = sps.sps_pic_height_max_in_luma_samples;
    let tmp_w = width.div_ceil(ctb_size);
    let tmp_h = height.div_ceil(ctb_size);

    sps.sps_subpic_info_present_flag = r.read_bit()?;
    if !sps.sps_subpic_info_present_flag {
        sps.subpics = vec![sps.subpic(0)];
        return Ok(());
    }
    if sps.sps_res_change_in_clvs_allowed_flag {
        return Err(invalid(
            "sps_subpic_info_present_flag is 1 with sps_res_change_in_clvs_allowed_flag 1"
                .to_string(),
        ));
    }
    let max_subpics = (tmp_w * tmp_h).min(MAX_SLICES);
    let n = r.read_ue_in("sps_num_subpics_minus1", 0, max_subpics - 1)?;
    sps.sps_num_subpics_minus1 = n as u16;
    let mut subpics = Vec::with_capacity(n as usize + 1);
    if n > 0 {
        sps.sps_independent_subpics_flag = r.read_bit()?;
        sps.sps_subpic_same_size_flag = r.read_bit()?;
        let wlen = ceil_log2(tmp_w) as u8;
        let hlen = ceil_log2(tmp_h) as u8;
        for i in 0..=n {
            let mut s = SubpicLayout::default();
            if i == 0 || !sps.sps_subpic_same_size_flag {
                if i > 0 {
                    if width > ctb_size {
                        s.ctu_top_left_x =
                            r.read_u_in("sps_subpic_ctu_top_left_x", wlen, 0, tmp_w - 1)?;
                    }
                    if height > ctb_size {
                        s.ctu_top_left_y =
                            r.read_u_in("sps_subpic_ctu_top_left_y", hlen, 0, tmp_h - 1)?;
                    }
                }
                let max_w = tmp_w - s.ctu_top_left_x - 1;
                let max_h = tmp_h - s.ctu_top_left_y - 1;
                s.width_minus1 = if i < n && width > ctb_size {
                    r.read_u_in("sps_subpic_width_minus1", wlen, 0, max_w)?
                } else {
                    max_w
                };
                s.height_minus1 = if i < n && height > ctb_size {
                    r.read_u_in("sps_subpic_height_minus1", hlen, 0, max_h)?
                } else {
                    max_h
                };
            } else {
                // 7.4.3.4 inference for sps_subpic_same_size_flag 1.
                let first: &SubpicLayout = &subpics[0];
                let (w, h) = (first.width_minus1 + 1, first.height_minus1 + 1);
                let cols = tmp_w / w;
                if !tmp_w.is_multiple_of(w)
                    || !tmp_h.is_multiple_of(h)
                    || n + 1 != cols * (tmp_h / h)
                {
                    return Err(invalid(format!(
                        "sps_subpic_same_size_flag: {}x{} CTU subpictures do not tile {tmp_w}x{tmp_h} CTUs into {}",
                        w,
                        h,
                        n + 1
                    )));
                }
                s.ctu_top_left_x = (i % cols) * w;
                s.ctu_top_left_y = (i / cols) * h;
                s.width_minus1 = w - 1;
                s.height_minus1 = h - 1;
            }
            if !sps.sps_independent_subpics_flag {
                s.treated_as_pic_flag = r.read_bit()?;
                s.loop_filter_across_subpic_enabled_flag = r.read_bit()?;
            } else {
                s.treated_as_pic_flag = true;
            }
            subpics.push(s);
        }
        check_subpics_tile_picture(&subpics, tmp_w, tmp_h)?;
    } else {
        subpics.push(SubpicLayout {
            ctu_top_left_x: 0,
            ctu_top_left_y: 0,
            width_minus1: tmp_w - 1,
            height_minus1: tmp_h - 1,
            treated_as_pic_flag: true,
            loop_filter_across_subpic_enabled_flag: false,
        });
    }
    sps.subpics = subpics;

    sps.sps_subpic_id_len_minus1 = r.read_ue_in("sps_subpic_id_len_minus1", 0, 15)? as u8;
    // 7.4.3.4: 1 << (sps_subpic_id_len_minus1 + 1) >= sps_num_subpics_minus1 + 1.
    if (1u32 << (sps.sps_subpic_id_len_minus1 + 1)) < n + 1 {
        return Err(invalid(format!(
            "sps_subpic_id_len_minus1 {} cannot give {} subpictures distinct ids",
            sps.sps_subpic_id_len_minus1,
            n + 1
        )));
    }
    sps.sps_subpic_id_mapping_explicitly_signalled_flag = r.read_bit()?;
    if sps.sps_subpic_id_mapping_explicitly_signalled_flag {
        sps.sps_subpic_id_mapping_present_flag = r.read_bit()?;
        if sps.sps_subpic_id_mapping_present_flag {
            for _ in 0..=n {
                sps.sps_subpic_id
                    .push(r.read_bits(sps.sps_subpic_id_len_minus1 + 1)?);
            }
        }
    }
    Ok(())
}

/// 6.3.1: the subpictures cover every CTU of the picture exactly once.
fn check_subpics_tile_picture(subpics: &[SubpicLayout], tmp_w: u32, tmp_h: u32) -> Result<()> {
    let mut covered = vec![false; (tmp_w * tmp_h) as usize];
    for (i, s) in subpics.iter().enumerate() {
        let right = s.ctu_top_left_x + s.width_minus1 + 1;
        let bottom = s.ctu_top_left_y + s.height_minus1 + 1;
        if right > tmp_w || bottom > tmp_h {
            return Err(invalid(format!("subpicture {i} extends past the picture")));
        }
        for y in s.ctu_top_left_y..bottom {
            for x in s.ctu_top_left_x..right {
                let c = &mut covered[(y * tmp_w + x) as usize];
                if *c {
                    return Err(invalid(format!(
                        "subpicture {i} overlaps an earlier subpicture at CTU ({x}, {y})"
                    )));
                }
                *c = true;
            }
        }
    }
    if let Some(pos) = covered.iter().position(|c| !c) {
        return Err(invalid(format!(
            "CTU ({}, {}) is in no subpicture",
            pos as u32 % tmp_w,
            pos as u32 / tmp_w
        )));
    }
    Ok(())
}

/// `profile_tier_level(profileTierPresentFlag, MaxNumSubLayersMinus1)` (H.266 7.3.3.1).
pub(crate) fn parse_profile_tier_level(
    r: &mut BitReader,
    profile_tier_present: bool,
    max_sublayers_minus1: u8,
) -> Result<ProfileTierLevel> {
    let mut ptl = ProfileTierLevel::default();
    if profile_tier_present {
        ptl.general_profile_idc = Profile::from(r.read_bits(7)? as u8);
        ptl.general_tier_flag = r.read_bit()?;
    }
    ptl.general_level_idc = r.read_bits(8)? as u8;
    ptl.ptl_frame_only_constraint_flag = r.read_bit()?;
    ptl.ptl_multilayer_enabled_flag = r.read_bit()?;
    if profile_tier_present {
        ptl.general_constraints_info = parse_general_constraints_info(r)?;
    }
    let n = usize::from(max_sublayers_minus1);
    let mut present = vec![false; n];
    for i in (0..n).rev() {
        present[i] = r.read_bit()?;
    }
    // ptl_reserved_zero_bit: decoders ignore the value (7.4.4.1).
    while !r.is_byte_aligned() {
        r.read_bit()?;
    }
    let mut level = vec![0u8; n + 1];
    level[n] = ptl.general_level_idc;
    for i in (0..n).rev() {
        level[i] = if present[i] {
            r.read_bits(8)? as u8
        } else {
            level[i + 1]
        };
    }
    ptl.ptl_sublayer_level_present_flag = present;
    ptl.sublayer_level_idc = level;
    if profile_tier_present {
        ptl.ptl_num_sub_profiles = r.read_bits(8)? as u8;
        for _ in 0..ptl.ptl_num_sub_profiles {
            ptl.general_sub_profile_idc.push(r.read_bits(32)?);
        }
    }
    Ok(ptl)
}

/// `general_constraints_info()` (H.266 7.3.3.2).
fn parse_general_constraints_info(r: &mut BitReader) -> Result<GeneralConstraintsInfo> {
    let mut gci = GeneralConstraintsInfo {
        gci_present_flag: r.read_bit()?,
        ..GeneralConstraintsInfo::default()
    };
    if gci.gci_present_flag {
        gci.gci_intra_only_constraint_flag = r.read_bit()?;
        gci.gci_all_layers_independent_constraint_flag = r.read_bit()?;
        gci.gci_one_au_only_constraint_flag = r.read_bit()?;
        gci.gci_sixteen_minus_max_bitdepth_constraint_idc =
            r.read_u_in("gci_sixteen_minus_max_bitdepth_constraint_idc", 4, 0, 8)? as u8;
        gci.gci_three_minus_max_chroma_format_constraint_idc = r.read_bits(2)? as u8;
        let mut flags = Vec::with_capacity(GCI_FLAG_NAMES.len());
        for _ in 0..16 {
            flags.push(r.read_bit()?);
        }
        gci.gci_three_minus_max_log2_ctu_size_constraint_idc = r.read_bits(2)? as u8;
        for _ in 0..44 {
            flags.push(r.read_bit()?);
        }
        gci.gci_num_additional_bits = r.read_bits(8)? as u8;
        let used = if gci.gci_num_additional_bits > 5 {
            for _ in 0..6 {
                flags.push(r.read_bit()?);
            }
            6
        } else {
            flags.extend([false; 6]);
            0
        };
        gci.num_reserved_bits = gci.gci_num_additional_bits - used;
        r.skip_bits(u64::from(gci.num_reserved_bits))?;
        gci.flags = flags;
    }
    r.read_zero_bits_to_byte_boundary("gci_alignment_zero_bit")?;
    Ok(gci)
}

/// `dpb_parameters(MaxSubLayersMinus1, subLayerInfoFlag)` (H.266 7.3.4), returned for every
/// sublayer `0..=max_sublayers_minus1` (the unsignalled lower ones equal the highest, 7.4.5).
pub(crate) fn parse_dpb_parameters(
    r: &mut BitReader,
    max_sublayers_minus1: u8,
    sublayer_info_flag: bool,
) -> Result<Vec<DpbParameters>> {
    let first = if sublayer_info_flag {
        0
    } else {
        max_sublayers_minus1
    };
    let mut out = vec![DpbParameters::default(); usize::from(max_sublayers_minus1) + 1];
    for i in first..=max_sublayers_minus1 {
        let buffering = r.read_ue_in("dpb_max_dec_pic_buffering_minus1", 0, MAX_DPB_SIZE - 1)?;
        let reorder = r.read_ue_in("dpb_max_num_reorder_pics", 0, buffering)?;
        let latency = r.read_ue_in("dpb_max_latency_increase_plus1", 0, u32::MAX - 1)?;
        let i = usize::from(i);
        if i > usize::from(first) {
            // 7.4.5: non-decreasing over sublayers.
            let prev = out[i - 1];
            if buffering < u32::from(prev.dpb_max_dec_pic_buffering_minus1)
                || reorder < u32::from(prev.dpb_max_num_reorder_pics)
            {
                return Err(invalid(format!(
                    "dpb_parameters of sublayer {i} below those of sublayer {}",
                    i - 1
                )));
            }
        }
        out[i] = DpbParameters {
            dpb_max_dec_pic_buffering_minus1: buffering as u8,
            dpb_max_num_reorder_pics: reorder as u8,
            dpb_max_latency_increase_plus1: latency,
        };
    }
    for i in 0..usize::from(first) {
        out[i] = out[usize::from(first)];
    }
    Ok(out)
}

fn parse_chroma_qp_table(r: &mut BitReader, qp_bd_offset: i32) -> Result<ChromaQpTable> {
    let start = r.read_se_in("sps_qp_table_start_minus26", -26 - qp_bd_offset, 36)?;
    let points = r.read_ue_in("sps_num_points_in_qp_table_minus1", 0, (36 - start) as u32)?;
    let mut table = ChromaQpTable {
        qp_table_start_minus26: start,
        num_points_in_qp_table_minus1: points,
        ..ChromaQpTable::default()
    };
    // 7.4.3.4 bounds the derived table (qpInVal up to 63); each delta fits in u(8) like FFmpeg.
    for _ in 0..=points {
        table
            .delta_qp_in_val_minus1
            .push(r.read_ue_in("sps_delta_qp_in_val_minus1", 0, 255)?);
        table
            .delta_qp_diff_val
            .push(r.read_ue_in("sps_delta_qp_diff_val", 0, 255)?);
    }
    Ok(table)
}

/// What `ref_pic_list_struct()` needs from the SPS.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RplContext {
    pub long_term_ref_pics: bool,
    pub inter_layer_prediction: bool,
    pub weighted: bool,
    pub log2_max_poc_lsb: u8,
}

impl RplContext {
    pub(crate) fn from_sps(sps: &Sps) -> Self {
        Self {
            long_term_ref_pics: sps.sps_long_term_ref_pics_flag,
            inter_layer_prediction: sps.sps_inter_layer_prediction_enabled_flag,
            weighted: sps.sps_weighted_pred_flag || sps.sps_weighted_bipred_flag,
            log2_max_poc_lsb: sps.sps_log2_max_pic_order_cnt_lsb_minus4 + 4,
        }
    }
}

/// `ref_pic_list_struct(listIdx, rplsIdx)` (H.266 7.3.10); `num_in_sps` is
/// `sps_num_ref_pic_lists[listIdx]` (`rpls_idx == num_in_sps` for a structure in a picture or
/// slice header).
pub(crate) fn parse_ref_pic_list_struct(
    r: &mut BitReader,
    rpls_idx: u32,
    num_in_sps: u32,
    ctx: &RplContext,
) -> Result<RefPicListStruct> {
    let num = r.read_ue_in("num_ref_entries", 0, MAX_REF_ENTRIES)?;
    let mut rpl = RefPicListStruct {
        num_ref_entries: num,
        ..RefPicListStruct::default()
    };
    if ctx.long_term_ref_pics && rpls_idx < num_in_sps && num > 0 {
        rpl.ltrp_in_header_flag = r.read_bit()?;
    } else if ctx.long_term_ref_pics && rpls_idx == num_in_sps {
        rpl.ltrp_in_header_flag = true;
    }
    for i in 0..num {
        let mut e = RefPicListEntry {
            st_ref_pic_flag: true,
            ..RefPicListEntry::default()
        };
        if ctx.inter_layer_prediction {
            e.inter_layer_ref_pic_flag = r.read_bit()?;
        }
        if !e.inter_layer_ref_pic_flag {
            if ctx.long_term_ref_pics {
                e.st_ref_pic_flag = r.read_bit()?;
            }
            if e.st_ref_pic_flag {
                e.abs_delta_poc_st = r.read_ue_in("abs_delta_poc_st", 0, (1 << 15) - 1)?;
                // 7.4.10 AbsDeltaPocSt: +1 except for a non-first entry with weighted prediction.
                let abs = if ctx.weighted && i != 0 {
                    e.abs_delta_poc_st
                } else {
                    e.abs_delta_poc_st + 1
                };
                if abs > 0 {
                    e.strp_entry_sign_flag = r.read_bit()?;
                }
            } else if !rpl.ltrp_in_header_flag {
                e.rpls_poc_lsb_lt = Some(r.read_bits(ctx.log2_max_poc_lsb)?);
            }
        } else {
            // The upper bound (NumDirectRefLayers - 1) needs the VPS.
            e.ilrp_idx = Some(r.read_ue_in("ilrp_idx", 0, 62)?);
        }
        rpl.entries.push(e);
    }
    Ok(rpl)
}

/// `sps_num_ver_virtual_boundaries` + positions (or the horizontal ones), 7.4.3.4 ranges:
/// at most 3, none when the dimension is at most 8, positions below `Ceil(size / 8) - 1`.
pub(crate) fn parse_virtual_boundaries(
    r: &mut BitReader,
    prefix: &str,
    size: u32,
) -> Result<Vec<u32>> {
    let max_count = if size <= 8 { 0 } else { 3 };
    let n = r.read_ue_in(&format!("{prefix}_num_virtual_boundaries"), 0, max_count)?;
    let max_pos = size.div_ceil(8).saturating_sub(2);
    (0..n)
        .map(|_| r.read_ue_in(&format!("{prefix}_virtual_boundary_pos_minus1"), 0, max_pos))
        .collect()
}

/// `general_timing_hrd_parameters()` (H.266 7.3.5.1).
pub(crate) fn parse_general_timing_hrd_parameters(
    r: &mut BitReader,
) -> Result<GeneralTimingHrdParameters> {
    let mut g = GeneralTimingHrdParameters {
        num_units_in_tick: r.read_bits(32)?,
        time_scale: r.read_bits(32)?,
        ..GeneralTimingHrdParameters::default()
    };
    // 7.4.6.1: both greater than 0.
    check_range(
        "num_units_in_tick",
        i64::from(g.num_units_in_tick),
        1,
        i64::from(u32::MAX),
    )?;
    check_range(
        "time_scale",
        i64::from(g.time_scale),
        1,
        i64::from(u32::MAX),
    )?;
    g.general_nal_hrd_params_present_flag = r.read_bit()?;
    g.general_vcl_hrd_params_present_flag = r.read_bit()?;
    if g.general_nal_hrd_params_present_flag || g.general_vcl_hrd_params_present_flag {
        g.general_same_pic_timing_in_all_ols_flag = r.read_bit()?;
        g.general_du_hrd_params_present_flag = r.read_bit()?;
        if g.general_du_hrd_params_present_flag {
            g.tick_divisor_minus2 = r.read_bits(8)? as u8;
        }
        g.bit_rate_scale = r.read_bits(4)? as u8;
        g.cpb_size_scale = r.read_bits(4)? as u8;
        if g.general_du_hrd_params_present_flag {
            g.cpb_size_du_scale = r.read_bits(4)? as u8;
        }
        g.hrd_cpb_cnt_minus1 = r.read_ue_in("hrd_cpb_cnt_minus1", 0, 31)?;
    }
    Ok(g)
}

/// `ols_timing_hrd_parameters(firstSubLayer, MaxSubLayersVal)` (H.266 7.3.5.2).
pub(crate) fn parse_ols_timing_hrd_parameters(
    r: &mut BitReader,
    first: u8,
    max_sublayers_minus1: u8,
    general: &GeneralTimingHrdParameters,
) -> Result<Vec<OlsTimingHrdSublayer>> {
    let mut out = Vec::new();
    for i in first..=max_sublayers_minus1 {
        let mut s = OlsTimingHrdSublayer {
            sublayer: i,
            fixed_pic_rate_general_flag: r.read_bit()?,
            ..OlsTimingHrdSublayer::default()
        };
        s.fixed_pic_rate_within_cvs_flag = if s.fixed_pic_rate_general_flag {
            true
        } else {
            r.read_bit()?
        };
        if s.fixed_pic_rate_within_cvs_flag {
            s.elemental_duration_in_tc_minus1 =
                r.read_ue_in("elemental_duration_in_tc_minus1", 0, 2047)?;
        } else if (general.general_nal_hrd_params_present_flag
            || general.general_vcl_hrd_params_present_flag)
            && general.hrd_cpb_cnt_minus1 == 0
        {
            s.low_delay_hrd_flag = r.read_bit()?;
        }
        if general.general_nal_hrd_params_present_flag {
            s.nal = parse_sublayer_hrd_parameters(r, general)?;
        }
        if general.general_vcl_hrd_params_present_flag {
            s.vcl = parse_sublayer_hrd_parameters(r, general)?;
        }
        out.push(s);
    }
    Ok(out)
}

/// `sublayer_hrd_parameters(subLayerId)` (H.266 7.3.5.3).
fn parse_sublayer_hrd_parameters(
    r: &mut BitReader,
    general: &GeneralTimingHrdParameters,
) -> Result<Vec<SublayerHrdCpb>> {
    let mut out = Vec::new();
    for _ in 0..=general.hrd_cpb_cnt_minus1 {
        let mut c = SublayerHrdCpb {
            bit_rate_value_minus1: r.read_ue_in("bit_rate_value_minus1", 0, u32::MAX - 1)?,
            cpb_size_value_minus1: r.read_ue_in("cpb_size_value_minus1", 0, u32::MAX - 1)?,
            ..SublayerHrdCpb::default()
        };
        if general.general_du_hrd_params_present_flag {
            c.cpb_size_du_value_minus1 =
                r.read_ue_in("cpb_size_du_value_minus1", 0, u32::MAX - 1)?;
            c.bit_rate_du_value_minus1 =
                r.read_ue_in("bit_rate_du_value_minus1", 0, u32::MAX - 1)?;
        }
        c.cbr_flag = r.read_bit()?;
        out.push(c);
    }
    Ok(out)
}

/// `vui_payload(payloadSize)` (H.266 D.2): `vui_parameters()` (H.274 7.2 / D.8) followed by
/// the payload extension and its alignment, `payload_size` bytes in all from the current byte
/// boundary.
fn parse_vui_payload(r: &mut BitReader, payload_size: u32, chroma: ChromaFormat) -> Result<Vui> {
    let start = r.position();
    let end = start + 8 * u64::from(payload_size);
    let mut v = Vui {
        vui_progressive_source_flag: r.read_bit()?,
        vui_interlaced_source_flag: r.read_bit()?,
        vui_non_packed_constraint_flag: r.read_bit()?,
        vui_non_projected_constraint_flag: r.read_bit()?,
        vui_aspect_ratio_info_present_flag: r.read_bit()?,
        ..Vui::default()
    };
    if v.vui_aspect_ratio_info_present_flag {
        v.vui_aspect_ratio_constant_flag = r.read_bit()?;
        v.vui_aspect_ratio_idc = r.read_bits(8)? as u8;
        if v.vui_aspect_ratio_idc == 255 {
            v.vui_sar_width = r.read_bits(16)? as u16;
            v.vui_sar_height = r.read_bits(16)? as u16;
        }
    }
    v.vui_overscan_info_present_flag = r.read_bit()?;
    if v.vui_overscan_info_present_flag {
        v.vui_overscan_appropriate_flag = r.read_bit()?;
    }
    v.vui_colour_description_present_flag = r.read_bit()?;
    if v.vui_colour_description_present_flag {
        v.vui_colour_primaries = r.read_bits(8)? as u8;
        v.vui_transfer_characteristics = r.read_bits(8)? as u8;
        v.vui_matrix_coeffs = r.read_bits(8)? as u8;
        v.vui_full_range_flag = r.read_bit()?;
    }
    v.vui_chroma_loc_info_present_flag = r.read_bit()?;
    if v.vui_chroma_loc_info_present_flag {
        if v.vui_progressive_source_flag && !v.vui_interlaced_source_flag {
            v.vui_chroma_sample_loc_type_frame =
                r.read_ue_in("vui_chroma_sample_loc_type_frame", 0, 6)?;
        } else {
            v.vui_chroma_sample_loc_type_top_field =
                r.read_ue_in("vui_chroma_sample_loc_type_top_field", 0, 6)?;
            v.vui_chroma_sample_loc_type_bottom_field =
                r.read_ue_in("vui_chroma_sample_loc_type_bottom_field", 0, 6)?;
        }
    } else if chroma != ChromaFormat::Chroma420 {
        // D.8: only 4:2:0 has inferred chroma sample locations.
        v.vui_chroma_sample_loc_type_frame = 0;
        v.vui_chroma_sample_loc_type_top_field = 0;
        v.vui_chroma_sample_loc_type_bottom_field = 0;
    }
    let used = r.position() - start;
    if r.position() > end {
        return Err(invalid(format!(
            "vui_parameters() takes {used} bits, more than the {payload_size}-byte vui_payload"
        )));
    }
    if r.position() < end {
        // more_data_in_payload(): vui_reserved_payload_extension_data, then
        // vui_payload_bit_equal_to_one and zero bits up to the end of the payload, so the
        // rest of the payload must hold at least one bit equal to 1.
        let mut one_seen = false;
        while r.position() < end {
            one_seen |= r.read_bit()?;
        }
        if !one_seen {
            return Err(invalid(
                "vui_payload has no vui_payload_bit_equal_to_one".to_string(),
            ));
        }
    }
    Ok(v)
}
