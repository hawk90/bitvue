//! HEVC Sequence Parameter Set (SPS) parsing.
//!
//! The SPS contains sequence-level coding parameters.

use crate::bitreader::{read_extension_data_flags, BitReader};
use crate::error::{HevcError, Result};
use crate::hrd::{parse_hrd_parameters, HrdParameters};
use crate::scaling_list::{parse_scaling_list_data, ScalingListData};
use crate::st_ref_pic_set::{parse_st_ref_pic_set, ShortTermRefPicSet};
use serde::{Deserialize, Serialize};

// Re-export ChromaFormat from bitvue_engine for backward compatibility
pub use bitvue_engine::ChromaFormat;

/// HEVC Profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Main,
    Main10,
    MainStillPicture,
    RangeExtensions,
    HighThroughput,
    Multiview,
    Scalable,
    Main3d,
    ScreenExtended,
    ScalableRangeExtensions,
    HighThroughputScreenExtended,
    Unknown(u8),
}

impl Profile {
    /// Get the profile IDC value.
    pub fn idc(&self) -> u8 {
        match self {
            Self::Main => 1,
            Self::Main10 => 2,
            Self::MainStillPicture => 3,
            Self::RangeExtensions => 4,
            Self::HighThroughput => 5,
            Self::Multiview => 6,
            Self::Scalable => 7,
            Self::Main3d => 8,
            Self::ScreenExtended => 9,
            Self::ScalableRangeExtensions => 10,
            Self::HighThroughputScreenExtended => 11,
            Self::Unknown(v) => *v,
        }
    }
}

impl From<u8> for Profile {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Main,
            2 => Self::Main10,
            3 => Self::MainStillPicture,
            4 => Self::RangeExtensions,
            5 => Self::HighThroughput,
            6 => Self::Multiview,
            7 => Self::Scalable,
            8 => Self::Main3d,
            9 => Self::ScreenExtended,
            10 => Self::ScalableRangeExtensions,
            11 => Self::HighThroughputScreenExtended,
            _ => Self::Unknown(value),
        }
    }
}

/// Profile, Tier, Level information.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileTierLevel {
    pub general_profile_space: u8,
    pub general_tier_flag: bool,
    pub general_profile_idc: Profile,
    pub general_profile_compatibility_flags: u32,
    pub general_progressive_source_flag: bool,
    pub general_interlaced_source_flag: bool,
    pub general_non_packed_constraint_flag: bool,
    pub general_frame_only_constraint_flag: bool,
    pub general_level_idc: u8,
    /// The 43 constraint / reserved bits after general_frame_only_constraint_flag and
    /// general_inbld_flag / general_reserved_zero_bit (7.3.3), MSB first (44 bits), as read.
    #[serde(default)]
    pub general_constraint_flags: u64,
    /// sub_layer_profile_present_flag[i] / sub_layer_level_present_flag[i] and the sub-layer
    /// profiles and levels, i in 0..sps_max_sub_layers_minus1.
    #[serde(default)]
    pub sub_layers: Vec<crate::vps::SubLayerProfileTierLevel>,
}

/// The pcm_enabled_flag fields of the SPS (7.3.2.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PcmParameters {
    pub pcm_sample_bit_depth_luma_minus1: u8,
    pub pcm_sample_bit_depth_chroma_minus1: u8,
    pub log2_min_pcm_luma_coding_block_size_minus3: u32,
    pub log2_diff_max_min_pcm_luma_coding_block_size: u32,
    pub pcm_loop_filter_disabled_flag: bool,
}

/// Video Usability Information (VUI).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VuiParameters {
    pub aspect_ratio_info_present_flag: bool,
    pub aspect_ratio_idc: Option<u8>,
    pub sar_width: Option<u16>,
    pub sar_height: Option<u16>,
    pub overscan_info_present_flag: bool,
    pub overscan_appropriate_flag: Option<bool>,
    pub video_signal_type_present_flag: bool,
    pub video_format: Option<u8>,
    pub video_full_range_flag: Option<bool>,
    pub colour_description_present_flag: Option<bool>,
    pub colour_primaries: Option<u8>,
    pub transfer_characteristics: Option<u8>,
    pub matrix_coeffs: Option<u8>,
    pub chroma_loc_info_present_flag: bool,
    #[serde(default)]
    pub chroma_sample_loc_type_top_field: Option<u32>,
    #[serde(default)]
    pub chroma_sample_loc_type_bottom_field: Option<u32>,
    #[serde(default)]
    pub neutral_chroma_indication_flag: bool,
    #[serde(default)]
    pub field_seq_flag: bool,
    #[serde(default)]
    pub frame_field_info_present_flag: bool,
    #[serde(default)]
    pub default_display_window_flag: bool,
    /// def_disp_win_{left,right,top,bottom}_offset (0 without default_display_window_flag).
    #[serde(default)]
    pub def_disp_win_left_offset: u32,
    #[serde(default)]
    pub def_disp_win_right_offset: u32,
    #[serde(default)]
    pub def_disp_win_top_offset: u32,
    #[serde(default)]
    pub def_disp_win_bottom_offset: u32,
    /// vui_timing_info_present_flag.
    pub timing_info_present_flag: bool,
    pub num_units_in_tick: Option<u32>,
    pub time_scale: Option<u32>,
    #[serde(default)]
    pub poc_proportional_to_timing_flag: bool,
    #[serde(default)]
    pub num_ticks_poc_diff_one_minus1: Option<u32>,
    #[serde(default)]
    pub hrd_parameters_present_flag: bool,
    /// hrd_parameters( 1, sps_max_sub_layers_minus1 ) (E.2.2).
    #[serde(default)]
    pub hrd_parameters: Option<HrdParameters>,
    #[serde(default)]
    pub bitstream_restriction_flag: bool,
    #[serde(default)]
    pub bitstream_restriction: Option<BitstreamRestriction>,
}

/// The bitstream_restriction_flag part of vui_parameters() (E.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BitstreamRestriction {
    pub tiles_fixed_structure_flag: bool,
    pub motion_vectors_over_pic_boundaries_flag: bool,
    pub restricted_ref_pic_lists_flag: bool,
    pub min_spatial_segmentation_idc: u32,
    pub max_bytes_per_pic_denom: u32,
    pub max_bits_per_min_cu_denom: u32,
    pub log2_max_mv_length_horizontal: u32,
    pub log2_max_mv_length_vertical: u32,
}

/// sps_range_extension() (7.3.2.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SpsRangeExtension {
    pub transform_skip_rotation_enabled_flag: bool,
    pub transform_skip_context_enabled_flag: bool,
    pub implicit_rdpcm_enabled_flag: bool,
    pub explicit_rdpcm_enabled_flag: bool,
    pub extended_precision_processing_flag: bool,
    pub intra_smoothing_disabled_flag: bool,
    pub high_precision_offsets_enabled_flag: bool,
    pub persistent_rice_adaptation_enabled_flag: bool,
    pub cabac_bypass_alignment_enabled_flag: bool,
}

/// sps_3d_extension() (I.7.3.2.2.5). The `[0]` / `[1]` arrays are indexed by d; the other fields
/// exist for one d only (d = 0: texture tools, d = 1: depth tools).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Sps3dExtension {
    pub iv_di_mc_enabled_flag: [bool; 2],
    pub iv_mv_scal_enabled_flag: [bool; 2],
    pub log2_ivmc_sub_pb_size_minus3: u32,
    pub iv_res_pred_enabled_flag: bool,
    pub depth_ref_enabled_flag: bool,
    pub vsp_mc_enabled_flag: bool,
    pub dbbp_enabled_flag: bool,
    pub tex_mc_enabled_flag: bool,
    pub log2_texmc_sub_pb_size_minus3: u32,
    pub intra_contour_enabled_flag: bool,
    pub intra_dc_only_wedge_enabled_flag: bool,
    pub cqt_cu_part_pred_enabled_flag: bool,
    pub inter_dc_only_enabled_flag: bool,
    pub skip_intra_enabled_flag: bool,
}

/// sps_scc_extension() (7.3.2.2.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SpsSccExtension {
    pub sps_curr_pic_ref_enabled_flag: bool,
    pub palette_mode_enabled_flag: bool,
    pub palette_max_size: u32,
    pub delta_palette_max_predictor_size: u32,
    pub sps_palette_predictor_initializers_present_flag: bool,
    /// sps_palette_predictor_initializer[comp][i]: 1 component for monochrome, else 3.
    pub sps_palette_predictor_initializers: Vec<Vec<u32>>,
    pub motion_vector_resolution_control_idc: u8,
    pub intra_boundary_filtering_disabled_flag: bool,
}

/// sps_extension_present_flag and the extensions after it (7.3.2.2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SpsExtension {
    pub sps_extension_present_flag: bool,
    pub sps_range_extension_flag: bool,
    pub sps_multilayer_extension_flag: bool,
    pub sps_3d_extension_flag: bool,
    pub sps_scc_extension_flag: bool,
    pub sps_extension_4bits: u8,
    pub range: Option<SpsRangeExtension>,
    /// sps_multilayer_extension(): inter_view_mv_vert_constraint_flag (F.7.3.2.2.4).
    pub inter_view_mv_vert_constraint_flag: Option<bool>,
    pub three_d: Option<Sps3dExtension>,
    pub scc: Option<SpsSccExtension>,
    /// sps_extension_data_flag: the bits up to the rbsp_stop_one_bit when sps_extension_4bits is
    /// not 0, not parsed.
    #[serde(default)]
    pub sps_extension_data_flag: Vec<bool>,
}

/// Sequence Parameter Set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sps {
    /// SPS ID (0-15).
    pub sps_video_parameter_set_id: u8,
    /// Maximum number of temporal sub-layers.
    pub sps_max_sub_layers_minus1: u8,
    /// Temporal ID nesting flag.
    pub sps_temporal_id_nesting_flag: bool,
    /// Profile, tier, level.
    pub profile_tier_level: ProfileTierLevel,
    /// SPS ID.
    pub sps_seq_parameter_set_id: u8,
    /// Chroma format.
    pub chroma_format_idc: ChromaFormat,
    /// Separate color plane flag (for 4:4:4).
    pub separate_colour_plane_flag: bool,
    /// Picture width in luma samples.
    pub pic_width_in_luma_samples: u32,
    /// Picture height in luma samples.
    pub pic_height_in_luma_samples: u32,
    /// Conformance window flag.
    pub conformance_window_flag: bool,
    /// Conformance window offsets.
    pub conf_win_left_offset: u32,
    pub conf_win_right_offset: u32,
    pub conf_win_top_offset: u32,
    pub conf_win_bottom_offset: u32,
    /// Bit depth for luma samples.
    pub bit_depth_luma_minus8: u8,
    /// Bit depth for chroma samples.
    pub bit_depth_chroma_minus8: u8,
    /// Log2 of max POC LSB.
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    /// Sub-layer ordering info present.
    pub sps_sub_layer_ordering_info_present_flag: bool,
    /// Max DPB size per sub-layer.
    pub sps_max_dec_pic_buffering_minus1: Vec<u8>,
    /// Max num reorder pics per sub-layer.
    pub sps_max_num_reorder_pics: Vec<u8>,
    /// Max latency increase per sub-layer.
    pub sps_max_latency_increase_plus1: Vec<u32>,
    /// Log2 of min luma coding block size.
    pub log2_min_luma_coding_block_size_minus3: u8,
    /// Log2 diff of max and min luma coding block size.
    pub log2_diff_max_min_luma_coding_block_size: u8,
    /// Log2 of min luma transform block size.
    pub log2_min_luma_transform_block_size_minus2: u8,
    /// Log2 diff of max and min luma transform block size.
    pub log2_diff_max_min_luma_transform_block_size: u8,
    /// Max transform hierarchy depth for inter.
    pub max_transform_hierarchy_depth_inter: u8,
    /// Max transform hierarchy depth for intra.
    pub max_transform_hierarchy_depth_intra: u8,
    /// Scaling list enabled.
    pub scaling_list_enabled_flag: bool,
    /// scaling_list_data() of the SPS (sps_scaling_list_data_present_flag).
    #[serde(default)]
    pub scaling_list_data: Option<ScalingListData>,
    /// AMP (asymmetric motion partition) enabled.
    pub amp_enabled_flag: bool,
    /// Sample adaptive offset enabled.
    pub sample_adaptive_offset_enabled_flag: bool,
    /// PCM enabled.
    pub pcm_enabled_flag: bool,
    /// The PCM fields when pcm_enabled_flag is 1.
    #[serde(default)]
    pub pcm: Option<PcmParameters>,
    /// Number of short-term reference picture sets.
    pub num_short_term_ref_pic_sets: u8,
    /// The short-term reference picture sets, st_ref_pic_set(0..num_short_term_ref_pic_sets).
    #[serde(default)]
    pub st_ref_pic_sets: Vec<ShortTermRefPicSet>,
    /// Long-term reference pics present.
    pub long_term_ref_pics_present_flag: bool,
    /// Number of long-term reference pics in SPS.
    pub num_long_term_ref_pics_sps: u8,
    /// lt_ref_pic_poc_lsb_sps[i].
    #[serde(default)]
    pub lt_ref_pic_poc_lsb_sps: Vec<u32>,
    /// used_by_curr_pic_lt_sps_flag[i].
    #[serde(default)]
    pub used_by_curr_pic_lt_sps_flag: Vec<bool>,
    /// Temporal MVP enabled.
    pub sps_temporal_mvp_enabled_flag: bool,
    /// Strong intra smoothing enabled.
    pub strong_intra_smoothing_enabled_flag: bool,
    /// VUI parameters present.
    pub vui_parameters_present_flag: bool,
    /// VUI parameters.
    pub vui_parameters: Option<VuiParameters>,
    /// sps_extension_present_flag and the SPS extensions (7.3.2.2.1).
    #[serde(default)]
    pub sps_extension: SpsExtension,
}

impl Sps {
    /// Get the actual bit depth for luma.
    pub fn bit_depth_luma(&self) -> u8 {
        self.bit_depth_luma_minus8 + 8
    }

    /// Get the actual bit depth for chroma.
    pub fn bit_depth_chroma(&self) -> u8 {
        self.bit_depth_chroma_minus8 + 8
    }

    /// Get the CTB (Coding Tree Block) size.
    pub fn ctb_size(&self) -> u32 {
        1 << (self.log2_min_luma_coding_block_size_minus3
            + 3
            + self.log2_diff_max_min_luma_coding_block_size)
    }

    /// Get min CB size.
    pub fn min_cb_size(&self) -> u32 {
        1 << (self.log2_min_luma_coding_block_size_minus3 + 3)
    }

    /// Get picture width in CTBs.
    pub fn pic_width_in_ctbs(&self) -> u32 {
        let ctb_size = self.ctb_size();
        self.pic_width_in_luma_samples.div_ceil(ctb_size)
    }

    /// Get picture height in CTBs.
    pub fn pic_height_in_ctbs(&self) -> u32 {
        let ctb_size = self.ctb_size();
        self.pic_height_in_luma_samples.div_ceil(ctb_size)
    }

    /// Get the display width (accounting for conformance window).
    pub fn display_width(&self) -> u32 {
        let sub_width_c = match self.chroma_format_idc {
            ChromaFormat::Chroma420 | ChromaFormat::Chroma422 => 2,
            _ => 1,
        };
        self.pic_width_in_luma_samples
            - sub_width_c * (self.conf_win_left_offset + self.conf_win_right_offset)
    }

    /// Get the display height (accounting for conformance window).
    pub fn display_height(&self) -> u32 {
        let sub_height_c = match self.chroma_format_idc {
            ChromaFormat::Chroma420 => 2,
            _ => 1,
        };
        self.pic_height_in_luma_samples
            - sub_height_c * (self.conf_win_top_offset + self.conf_win_bottom_offset)
    }

    /// Get max POC LSB value.
    pub fn max_poc_lsb(&self) -> u32 {
        1 << (self.log2_max_pic_order_cnt_lsb_minus4 + 4)
    }

    /// sps_max_dec_pic_buffering_minus1[sps_max_sub_layers_minus1]: the bound on the size of a
    /// short-term RPS (7.4.8).
    pub fn max_dec_pic_buffering_minus1(&self) -> u32 {
        self.sps_max_dec_pic_buffering_minus1
            .last()
            .copied()
            .map_or(0, u32::from)
    }
}

/// profile_tier_level( 1, sps_max_sub_layers_minus1 ) (7.3.3), read as in the VPS.
fn parse_profile_tier_level(
    reader: &mut BitReader,
    max_num_sub_layers_minus1: u8,
) -> Result<ProfileTierLevel> {
    let general = crate::vps::parse_profile_tier_level(reader, max_num_sub_layers_minus1)?;
    Ok(ProfileTierLevel {
        general_profile_space: general.general_profile_space,
        general_tier_flag: general.general_tier_flag,
        general_profile_idc: Profile::from(general.general_profile_idc),
        general_profile_compatibility_flags: general.general_profile_compatibility_flag,
        general_progressive_source_flag: general.general_progressive_source_flag,
        general_interlaced_source_flag: general.general_interlaced_source_flag,
        general_non_packed_constraint_flag: general.general_non_packed_constraint_flag,
        general_frame_only_constraint_flag: general.general_frame_only_constraint_flag,
        general_level_idc: general.general_level_idc,
        general_constraint_flags: general.general_constraint_flags,
        sub_layers: general.sub_layer_profile_tier_level,
    })
}

/// Parse SPS from RBSP data.
pub fn parse_sps(rbsp: &[u8]) -> Result<Sps> {
    let mut reader = BitReader::new(rbsp);

    let sps_video_parameter_set_id = reader.read_bits(4)? as u8;
    let sps_max_sub_layers_minus1 = reader.read_bits(3)? as u8;

    // SECURITY: Validate sub layers to prevent excessive allocation
    const MAX_SUB_LAYERS: u8 = 7; // Maximum per HEVC spec (3 bits)
    if sps_max_sub_layers_minus1 > MAX_SUB_LAYERS {
        return Err(HevcError::InvalidData(format!(
            "sps_max_sub_layers_minus1 {} exceeds maximum {}",
            sps_max_sub_layers_minus1, MAX_SUB_LAYERS
        )));
    }

    let sps_temporal_id_nesting_flag = reader.read_bit()?;

    let profile_tier_level = parse_profile_tier_level(&mut reader, sps_max_sub_layers_minus1)?;

    let sps_seq_parameter_set_id = reader.read_ue()? as u8;
    let chroma_format_idc = ChromaFormat::from(reader.read_ue()? as u8);

    let separate_colour_plane_flag = if chroma_format_idc == ChromaFormat::Chroma444 {
        reader.read_bit()?
    } else {
        false
    };

    // SECURITY: Validate picture dimensions to prevent excessive allocation
    const MAX_PIC_DIMENSION: u32 = 16384; // 16K maximum per HEVC spec
    let pic_width_in_luma_samples =
        reader.read_ue_at_most("pic_width_in_luma_samples", MAX_PIC_DIMENSION)?;
    let pic_height_in_luma_samples =
        reader.read_ue_at_most("pic_height_in_luma_samples", MAX_PIC_DIMENSION)?;

    let conformance_window_flag = reader.read_bit()?;
    let (conf_win_left_offset, conf_win_right_offset, conf_win_top_offset, conf_win_bottom_offset) =
        if conformance_window_flag {
            (
                reader.read_ue()?,
                reader.read_ue()?,
                reader.read_ue()?,
                reader.read_ue()?,
            )
        } else {
            (0, 0, 0, 0)
        };

    let bit_depth_luma_minus8 = reader.read_ue_at_most("bit_depth_luma_minus8", 8)? as u8;
    let bit_depth_chroma_minus8 = reader.read_ue_at_most("bit_depth_chroma_minus8", 8)? as u8;
    let log2_max_pic_order_cnt_lsb_minus4 =
        reader.read_ue_at_most("log2_max_pic_order_cnt_lsb_minus4", 12)? as u8;

    let sps_sub_layer_ordering_info_present_flag = reader.read_bit()?;
    let (
        sps_max_dec_pic_buffering_minus1,
        sps_max_num_reorder_pics,
        sps_max_latency_increase_plus1,
    ) = parse_sub_layer_ordering_info(
        &mut reader,
        sps_sub_layer_ordering_info_present_flag,
        sps_max_sub_layers_minus1,
    )?;

    let log2_min_luma_coding_block_size_minus3 = reader.read_ue()?;
    let log2_diff_max_min_luma_coding_block_size = reader.read_ue()?;
    let log2_min_luma_transform_block_size_minus2 = reader.read_ue()?;
    let log2_diff_max_min_luma_transform_block_size = reader.read_ue()?;
    check_block_sizes(
        log2_min_luma_coding_block_size_minus3,
        log2_diff_max_min_luma_coding_block_size,
        log2_min_luma_transform_block_size_minus2,
        log2_diff_max_min_luma_transform_block_size,
    )?;
    // All four are <= 6 after check_block_sizes.
    let log2_min_luma_coding_block_size_minus3 = log2_min_luma_coding_block_size_minus3 as u8;
    let log2_diff_max_min_luma_coding_block_size = log2_diff_max_min_luma_coding_block_size as u8;
    let log2_min_luma_transform_block_size_minus2 = log2_min_luma_transform_block_size_minus2 as u8;
    let log2_diff_max_min_luma_transform_block_size =
        log2_diff_max_min_luma_transform_block_size as u8;
    let max_transform_hierarchy_depth_inter = reader.read_ue()? as u8;
    let max_transform_hierarchy_depth_intra = reader.read_ue()? as u8;

    let scaling_list_enabled_flag = reader.read_bit()?;
    let scaling_list_data = if scaling_list_enabled_flag && reader.read_bit()? {
        Some(parse_scaling_list_data(&mut reader)?)
    } else {
        None
    };

    let amp_enabled_flag = reader.read_bit()?;
    let sample_adaptive_offset_enabled_flag = reader.read_bit()?;

    let pcm_enabled_flag = reader.read_bit()?;
    let pcm = if pcm_enabled_flag {
        Some(parse_pcm_parameters(&mut reader)?)
    } else {
        None
    };

    // num_short_term_ref_pic_sets: 0..=64, num_long_term_ref_pics_sps: 0..=32 (7.4.3.2.1).
    let num_short_term_ref_pic_sets =
        reader.read_ue_at_most("num_short_term_ref_pic_sets", 64)? as u8;
    let max_dpb_minus1 = sps_max_dec_pic_buffering_minus1
        .last()
        .copied()
        .map_or(0, u32::from);
    let mut st_ref_pic_sets = Vec::with_capacity(num_short_term_ref_pic_sets as usize);
    for idx in 0..num_short_term_ref_pic_sets as usize {
        let set = parse_st_ref_pic_set(
            &mut reader,
            idx,
            num_short_term_ref_pic_sets as usize,
            &st_ref_pic_sets,
            max_dpb_minus1,
        )?;
        st_ref_pic_sets.push(set);
    }

    let long_term_ref_pics_present_flag = reader.read_bit()?;
    let (num_long_term_ref_pics_sps, lt_ref_pic_poc_lsb_sps, used_by_curr_pic_lt_sps_flag) =
        if long_term_ref_pics_present_flag {
            parse_long_term_ref_pics_sps(&mut reader, log2_max_pic_order_cnt_lsb_minus4 + 4)?
        } else {
            (0, Vec::new(), Vec::new())
        };

    let sps_temporal_mvp_enabled_flag = reader.read_bit()?;
    let strong_intra_smoothing_enabled_flag = reader.read_bit()?;

    let vui_parameters_present_flag = reader.read_bit()?;
    let vui_parameters = if vui_parameters_present_flag {
        Some(parse_vui_parameters(
            &mut reader,
            sps_max_sub_layers_minus1,
        )?)
    } else {
        None
    };

    let bit_depth_luma = bit_depth_luma_minus8 + 8;
    let bit_depth_chroma = bit_depth_chroma_minus8 + 8;
    let sps_extension = parse_sps_extension(
        &mut reader,
        chroma_format_idc == ChromaFormat::Monochrome,
        bit_depth_luma,
        bit_depth_chroma,
    )?;

    reader.expect_rbsp_trailing_bits("SPS")?;

    Ok(Sps {
        sps_video_parameter_set_id,
        sps_max_sub_layers_minus1,
        sps_temporal_id_nesting_flag,
        profile_tier_level,
        sps_seq_parameter_set_id,
        chroma_format_idc,
        separate_colour_plane_flag,
        pic_width_in_luma_samples,
        pic_height_in_luma_samples,
        conformance_window_flag,
        conf_win_left_offset,
        conf_win_right_offset,
        conf_win_top_offset,
        conf_win_bottom_offset,
        bit_depth_luma_minus8,
        bit_depth_chroma_minus8,
        log2_max_pic_order_cnt_lsb_minus4,
        sps_sub_layer_ordering_info_present_flag,
        sps_max_dec_pic_buffering_minus1,
        sps_max_num_reorder_pics,
        sps_max_latency_increase_plus1,
        log2_min_luma_coding_block_size_minus3,
        log2_diff_max_min_luma_coding_block_size,
        log2_min_luma_transform_block_size_minus2,
        log2_diff_max_min_luma_transform_block_size,
        max_transform_hierarchy_depth_inter,
        max_transform_hierarchy_depth_intra,
        scaling_list_enabled_flag,
        scaling_list_data,
        amp_enabled_flag,
        sample_adaptive_offset_enabled_flag,
        pcm_enabled_flag,
        pcm,
        num_short_term_ref_pic_sets,
        st_ref_pic_sets,
        long_term_ref_pics_present_flag,
        num_long_term_ref_pics_sps,
        lt_ref_pic_poc_lsb_sps,
        used_by_curr_pic_lt_sps_flag,
        sps_temporal_mvp_enabled_flag,
        strong_intra_smoothing_enabled_flag,
        vui_parameters_present_flag,
        vui_parameters,
        sps_extension,
    })
}

/// The sps_max_dec_pic_buffering_minus1 / sps_max_num_reorder_pics /
/// sps_max_latency_increase_plus1 loop: every sub-layer when the ordering info is present, else
/// only the highest one (the others stay 0).
fn parse_sub_layer_ordering_info(
    reader: &mut BitReader,
    present: bool,
    max_sub_layers_minus1: u8,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u32>)> {
    let count = usize::from(max_sub_layers_minus1) + 1;
    let mut dec_pic_buffering_minus1 = vec![0u8; count];
    let mut num_reorder_pics = vec![0u8; count];
    let mut latency_increase_plus1 = vec![0u32; count];
    let start = if present { 0 } else { count - 1 };
    for i in start..count {
        // MaxDpbSize is at most 16 (A.4.2).
        dec_pic_buffering_minus1[i] =
            reader.read_ue_at_most("sps_max_dec_pic_buffering_minus1", 15)? as u8;
        num_reorder_pics[i] = reader.read_ue()? as u8;
        latency_increase_plus1[i] = reader.read_ue()?;
    }
    Ok((
        dec_pic_buffering_minus1,
        num_reorder_pics,
        latency_increase_plus1,
    ))
}

/// pcm_sample_bit_depth_luma_minus1 through pcm_loop_filter_disabled_flag.
fn parse_pcm_parameters(reader: &mut BitReader) -> Result<PcmParameters> {
    Ok(PcmParameters {
        pcm_sample_bit_depth_luma_minus1: reader.read_bits(4)? as u8,
        pcm_sample_bit_depth_chroma_minus1: reader.read_bits(4)? as u8,
        log2_min_pcm_luma_coding_block_size_minus3: reader.read_ue()?,
        log2_diff_max_min_pcm_luma_coding_block_size: reader.read_ue()?,
        pcm_loop_filter_disabled_flag: reader.read_bit()?,
    })
}

/// num_long_term_ref_pics_sps (0..=32, 7.4.3.2.1) and its lt_ref_pic_poc_lsb_sps (`lsb_bits`
/// each) / used_by_curr_pic_lt_sps_flag pairs.
fn parse_long_term_ref_pics_sps(
    reader: &mut BitReader,
    lsb_bits: u8,
) -> Result<(u8, Vec<u32>, Vec<bool>)> {
    let count = reader.read_ue_at_most("num_long_term_ref_pics_sps", 32)? as u8;
    let mut poc_lsb = Vec::new();
    let mut used_by_curr_pic = Vec::new();
    for _ in 0..count {
        poc_lsb.push(reader.read_bits(lsb_bits)?);
        used_by_curr_pic.push(reader.read_bit()?);
    }
    Ok((count, poc_lsb, used_by_curr_pic))
}

/// Check the coding/transform block size log2 fields (7.4.3.2.1) before they reach the shifts in
/// `Sps::ctb_size`, `Sps::min_cb_size` and the slice address width.
///
/// - CtbLog2SizeY = MinCbLog2SizeY + diff: 4..=6 (16x16 to 64x64 CTB).
/// - MinTbLog2SizeY < MinCbLog2SizeY.
/// - MaxTbLog2SizeY <= Min(CtbLog2SizeY, 5).
///
/// Sums are taken in u64 so any ue(v) value is compared without overflow.
fn check_block_sizes(
    min_cb_minus3: u32,
    diff_cb: u32,
    min_tb_minus2: u32,
    diff_tb: u32,
) -> Result<()> {
    let min_cb = u64::from(min_cb_minus3) + 3;
    let ctb = min_cb + u64::from(diff_cb);
    if !(4..=6).contains(&ctb) {
        return Err(HevcError::InvalidData(format!(
            "CtbLog2SizeY {} (log2_min_luma_coding_block_size_minus3 {} + 3 + \
             log2_diff_max_min_luma_coding_block_size {}) outside 4..=6",
            ctb, min_cb_minus3, diff_cb
        )));
    }
    let min_tb = u64::from(min_tb_minus2) + 2;
    if min_tb >= min_cb {
        return Err(HevcError::InvalidData(format!(
            "MinTbLog2SizeY {} (log2_min_luma_transform_block_size_minus2 {} + 2) \
             not below MinCbLog2SizeY {}",
            min_tb, min_tb_minus2, min_cb
        )));
    }
    let max_tb = min_tb + u64::from(diff_tb);
    let max_tb_limit = ctb.min(5);
    if max_tb > max_tb_limit {
        return Err(HevcError::InvalidData(format!(
            "MaxTbLog2SizeY {} (log2_diff_max_min_luma_transform_block_size {}) exceeds {}",
            max_tb, diff_tb, max_tb_limit
        )));
    }
    Ok(())
}

/// Parse vui_parameters( ) (E.2.1).
#[allow(clippy::field_reassign_with_default)]
fn parse_vui_parameters(
    reader: &mut BitReader,
    sps_max_sub_layers_minus1: u8,
) -> Result<VuiParameters> {
    let mut vui = VuiParameters::default();

    vui.aspect_ratio_info_present_flag = reader.read_bit()?;
    if vui.aspect_ratio_info_present_flag {
        vui.aspect_ratio_idc = Some(reader.read_bits(8)? as u8);
        if vui.aspect_ratio_idc == Some(255) {
            // Extended_SAR
            vui.sar_width = Some(reader.read_bits(16)? as u16);
            vui.sar_height = Some(reader.read_bits(16)? as u16);
        }
    }

    vui.overscan_info_present_flag = reader.read_bit()?;
    if vui.overscan_info_present_flag {
        vui.overscan_appropriate_flag = Some(reader.read_bit()?);
    }

    vui.video_signal_type_present_flag = reader.read_bit()?;
    if vui.video_signal_type_present_flag {
        vui.video_format = Some(reader.read_bits(3)? as u8);
        vui.video_full_range_flag = Some(reader.read_bit()?);
        vui.colour_description_present_flag = Some(reader.read_bit()?);
        if vui.colour_description_present_flag == Some(true) {
            vui.colour_primaries = Some(reader.read_bits(8)? as u8);
            vui.transfer_characteristics = Some(reader.read_bits(8)? as u8);
            vui.matrix_coeffs = Some(reader.read_bits(8)? as u8);
        }
    }

    vui.chroma_loc_info_present_flag = reader.read_bit()?;
    if vui.chroma_loc_info_present_flag {
        // 0..=5 (E.3.1)
        vui.chroma_sample_loc_type_top_field =
            Some(reader.read_ue_at_most("chroma_sample_loc_type_top_field", 5)?);
        vui.chroma_sample_loc_type_bottom_field =
            Some(reader.read_ue_at_most("chroma_sample_loc_type_bottom_field", 5)?);
    }

    vui.neutral_chroma_indication_flag = reader.read_bit()?;
    vui.field_seq_flag = reader.read_bit()?;
    vui.frame_field_info_present_flag = reader.read_bit()?;

    vui.default_display_window_flag = reader.read_bit()?;
    if vui.default_display_window_flag {
        vui.def_disp_win_left_offset = reader.read_ue()?;
        vui.def_disp_win_right_offset = reader.read_ue()?;
        vui.def_disp_win_top_offset = reader.read_ue()?;
        vui.def_disp_win_bottom_offset = reader.read_ue()?;
    }

    vui.timing_info_present_flag = reader.read_bit()?;
    if vui.timing_info_present_flag {
        vui.num_units_in_tick = Some(reader.read_bits(32)?);
        vui.time_scale = Some(reader.read_bits(32)?);
        vui.poc_proportional_to_timing_flag = reader.read_bit()?;
        if vui.poc_proportional_to_timing_flag {
            vui.num_ticks_poc_diff_one_minus1 = Some(reader.read_ue()?);
        }
        vui.hrd_parameters_present_flag = reader.read_bit()?;
        if vui.hrd_parameters_present_flag {
            vui.hrd_parameters = Some(parse_hrd_parameters(
                reader,
                true,
                sps_max_sub_layers_minus1,
            )?);
        }
    }

    vui.bitstream_restriction_flag = reader.read_bit()?;
    if vui.bitstream_restriction_flag {
        vui.bitstream_restriction = Some(BitstreamRestriction {
            tiles_fixed_structure_flag: reader.read_bit()?,
            motion_vectors_over_pic_boundaries_flag: reader.read_bit()?,
            restricted_ref_pic_lists_flag: reader.read_bit()?,
            // Ranges of E.3.1.
            min_spatial_segmentation_idc: reader
                .read_ue_at_most("min_spatial_segmentation_idc", 4095)?,
            max_bytes_per_pic_denom: reader.read_ue_at_most("max_bytes_per_pic_denom", 16)?,
            max_bits_per_min_cu_denom: reader.read_ue_at_most("max_bits_per_min_cu_denom", 16)?,
            log2_max_mv_length_horizontal: reader
                .read_ue_at_most("log2_max_mv_length_horizontal", 15)?,
            log2_max_mv_length_vertical: reader
                .read_ue_at_most("log2_max_mv_length_vertical", 15)?,
        });
    }

    Ok(vui)
}

/// sps_extension_present_flag through the last SPS extension and the sps_extension_data_flag
/// bits (7.3.2.2.1).
fn parse_sps_extension(
    reader: &mut BitReader,
    monochrome: bool,
    bit_depth_luma: u8,
    bit_depth_chroma: u8,
) -> Result<SpsExtension> {
    let mut ext = SpsExtension {
        sps_extension_present_flag: reader.read_bit()?,
        ..SpsExtension::default()
    };
    if !ext.sps_extension_present_flag {
        return Ok(ext);
    }
    ext.sps_range_extension_flag = reader.read_bit()?;
    ext.sps_multilayer_extension_flag = reader.read_bit()?;
    ext.sps_3d_extension_flag = reader.read_bit()?;
    ext.sps_scc_extension_flag = reader.read_bit()?;
    ext.sps_extension_4bits = reader.read_bits(4)? as u8;

    if ext.sps_range_extension_flag {
        ext.range = Some(SpsRangeExtension {
            transform_skip_rotation_enabled_flag: reader.read_bit()?,
            transform_skip_context_enabled_flag: reader.read_bit()?,
            implicit_rdpcm_enabled_flag: reader.read_bit()?,
            explicit_rdpcm_enabled_flag: reader.read_bit()?,
            extended_precision_processing_flag: reader.read_bit()?,
            intra_smoothing_disabled_flag: reader.read_bit()?,
            high_precision_offsets_enabled_flag: reader.read_bit()?,
            persistent_rice_adaptation_enabled_flag: reader.read_bit()?,
            cabac_bypass_alignment_enabled_flag: reader.read_bit()?,
        });
    }
    if ext.sps_multilayer_extension_flag {
        ext.inter_view_mv_vert_constraint_flag = Some(reader.read_bit()?);
    }
    if ext.sps_3d_extension_flag {
        ext.three_d = Some(parse_sps_3d_extension(reader)?);
    }
    if ext.sps_scc_extension_flag {
        ext.scc = Some(parse_sps_scc_extension(
            reader,
            monochrome,
            bit_depth_luma,
            bit_depth_chroma,
        )?);
    }
    if ext.sps_extension_4bits != 0 {
        ext.sps_extension_data_flag = read_extension_data_flags(reader)?;
    }
    Ok(ext)
}

/// sps_3d_extension() (I.7.3.2.2.5).
fn parse_sps_3d_extension(reader: &mut BitReader) -> Result<Sps3dExtension> {
    let mut e = Sps3dExtension::default();
    // d = 0
    e.iv_di_mc_enabled_flag[0] = reader.read_bit()?;
    e.iv_mv_scal_enabled_flag[0] = reader.read_bit()?;
    e.log2_ivmc_sub_pb_size_minus3 = reader.read_ue()?;
    e.iv_res_pred_enabled_flag = reader.read_bit()?;
    e.depth_ref_enabled_flag = reader.read_bit()?;
    e.vsp_mc_enabled_flag = reader.read_bit()?;
    e.dbbp_enabled_flag = reader.read_bit()?;
    // d = 1
    e.iv_di_mc_enabled_flag[1] = reader.read_bit()?;
    e.iv_mv_scal_enabled_flag[1] = reader.read_bit()?;
    e.tex_mc_enabled_flag = reader.read_bit()?;
    e.log2_texmc_sub_pb_size_minus3 = reader.read_ue()?;
    e.intra_contour_enabled_flag = reader.read_bit()?;
    e.intra_dc_only_wedge_enabled_flag = reader.read_bit()?;
    e.cqt_cu_part_pred_enabled_flag = reader.read_bit()?;
    e.inter_dc_only_enabled_flag = reader.read_bit()?;
    e.skip_intra_enabled_flag = reader.read_bit()?;
    Ok(e)
}

/// palette_max_size: 0..=64; PaletteMaxPredictorSize = palette_max_size +
/// delta_palette_max_predictor_size: at most 128 (7.4.3.3.8).
const MAX_PALETTE_SIZE: u32 = 64;
const MAX_PALETTE_PREDICTOR_SIZE: u32 = 128;

/// sps_scc_extension() (7.3.2.2.3).
fn parse_sps_scc_extension(
    reader: &mut BitReader,
    monochrome: bool,
    bit_depth_luma: u8,
    bit_depth_chroma: u8,
) -> Result<SpsSccExtension> {
    let mut e = SpsSccExtension {
        sps_curr_pic_ref_enabled_flag: reader.read_bit()?,
        palette_mode_enabled_flag: reader.read_bit()?,
        ..SpsSccExtension::default()
    };
    if e.palette_mode_enabled_flag {
        e.palette_max_size = reader.read_ue_at_most("palette_max_size", MAX_PALETTE_SIZE)?;
        e.delta_palette_max_predictor_size = reader.read_ue_at_most(
            "delta_palette_max_predictor_size",
            MAX_PALETTE_PREDICTOR_SIZE - e.palette_max_size,
        )?;
        e.sps_palette_predictor_initializers_present_flag = reader.read_bit()?;
        if e.sps_palette_predictor_initializers_present_flag {
            let max_predictor_size = e.palette_max_size + e.delta_palette_max_predictor_size;
            // 0..=PaletteMaxPredictorSize - 1, so a PaletteMaxPredictorSize of 0 allows none.
            let minus1 = reader.read_ue()?;
            if minus1 >= max_predictor_size {
                return Err(HevcError::InvalidData(format!(
                    "sps_num_palette_predictor_initializers_minus1 {} not below \
                     PaletteMaxPredictorSize {}",
                    minus1, max_predictor_size
                )));
            }
            let num_comps = if monochrome { 1 } else { 3 };
            for comp in 0..num_comps {
                let bits = if comp == 0 {
                    bit_depth_luma
                } else {
                    bit_depth_chroma
                };
                let mut values = Vec::with_capacity(minus1 as usize + 1);
                for _ in 0..=minus1 {
                    values.push(reader.read_bits(bits)?);
                }
                e.sps_palette_predictor_initializers.push(values);
            }
        }
    }
    e.motion_vector_resolution_control_idc = reader.read_bits(2)? as u8;
    e.intra_boundary_filtering_disabled_flag = reader.read_bit()?;
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sps_derived_values() {
        let sps = Sps {
            sps_video_parameter_set_id: 0,
            sps_max_sub_layers_minus1: 0,
            sps_temporal_id_nesting_flag: true,
            profile_tier_level: ProfileTierLevel {
                general_profile_space: 0,
                general_tier_flag: false,
                general_profile_idc: Profile::Main,
                general_profile_compatibility_flags: 0,
                general_progressive_source_flag: true,
                general_interlaced_source_flag: false,
                general_non_packed_constraint_flag: false,
                general_frame_only_constraint_flag: true,
                general_level_idc: 120, // Level 4.0
                general_constraint_flags: 0,
                sub_layers: Vec::new(),
            },
            sps_seq_parameter_set_id: 0,
            chroma_format_idc: ChromaFormat::Chroma420,
            separate_colour_plane_flag: false,
            pic_width_in_luma_samples: 1920,
            pic_height_in_luma_samples: 1080,
            conformance_window_flag: false,
            conf_win_left_offset: 0,
            conf_win_right_offset: 0,
            conf_win_top_offset: 0,
            conf_win_bottom_offset: 0,
            bit_depth_luma_minus8: 0,
            bit_depth_chroma_minus8: 0,
            log2_max_pic_order_cnt_lsb_minus4: 4,
            sps_sub_layer_ordering_info_present_flag: false,
            sps_max_dec_pic_buffering_minus1: vec![4],
            sps_max_num_reorder_pics: vec![2],
            sps_max_latency_increase_plus1: vec![0],
            log2_min_luma_coding_block_size_minus3: 0, // MinCbSize = 8
            log2_diff_max_min_luma_coding_block_size: 3, // CTB = 64
            log2_min_luma_transform_block_size_minus2: 0,
            log2_diff_max_min_luma_transform_block_size: 3,
            max_transform_hierarchy_depth_inter: 2,
            max_transform_hierarchy_depth_intra: 2,
            scaling_list_enabled_flag: false,
            amp_enabled_flag: true,
            sample_adaptive_offset_enabled_flag: true,
            pcm_enabled_flag: false,
            pcm: None,
            num_short_term_ref_pic_sets: 0,
            long_term_ref_pics_present_flag: false,
            num_long_term_ref_pics_sps: 0,
            scaling_list_data: None,
            st_ref_pic_sets: Vec::new(),
            lt_ref_pic_poc_lsb_sps: Vec::new(),
            used_by_curr_pic_lt_sps_flag: Vec::new(),
            sps_temporal_mvp_enabled_flag: true,
            strong_intra_smoothing_enabled_flag: true,
            vui_parameters_present_flag: false,
            vui_parameters: None,
            sps_extension: SpsExtension::default(),
        };

        assert_eq!(sps.bit_depth_luma(), 8);
        assert_eq!(sps.bit_depth_chroma(), 8);
        assert_eq!(sps.ctb_size(), 64);
        assert_eq!(sps.min_cb_size(), 8);
        assert_eq!(sps.pic_width_in_ctbs(), 30); // 1920 / 64 = 30
        assert_eq!(sps.pic_height_in_ctbs(), 17); // 1080 / 64 = 16.875 -> 17
        assert_eq!(sps.max_poc_lsb(), 256); // 2^8
    }
}
