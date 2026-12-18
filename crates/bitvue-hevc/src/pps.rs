//! HEVC Picture Parameter Set (PPS) parsing.
//!
//! PPS contains picture-level parameters referenced by slice headers.
//! It is defined in ITU-T H.265 Section 7.3.2.3.

use crate::bitreader::{read_extension_data_flags, BitReader};
use crate::error::{HevcError, Result};
use crate::scaling_list::{parse_scaling_list_data, ScalingListData};
use serde::{Deserialize, Serialize};

/// HEVC Picture Parameter Set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pps {
    /// PPS ID (0-63).
    pub pps_pic_parameter_set_id: u8,
    /// Referenced SPS ID (0-15).
    pub pps_seq_parameter_set_id: u8,
    /// Dependent slice segments enabled.
    pub dependent_slice_segments_enabled_flag: bool,
    /// Output flag present in slice header.
    pub output_flag_present_flag: bool,
    /// Number of extra slice header bits.
    pub num_extra_slice_header_bits: u8,
    /// Sign data hiding enabled.
    pub sign_data_hiding_enabled_flag: bool,
    /// CABAC init present in slice header.
    pub cabac_init_present_flag: bool,
    /// Number of reference pictures in list 0 default.
    pub num_ref_idx_l0_default_active_minus1: u8,
    /// Number of reference pictures in list 1 default.
    pub num_ref_idx_l1_default_active_minus1: u8,
    /// Initial QP value.
    pub init_qp_minus26: i8,
    /// Constrained intra prediction.
    pub constrained_intra_pred_flag: bool,
    /// Transform skip enabled.
    pub transform_skip_enabled_flag: bool,
    /// CU QP delta enabled.
    pub cu_qp_delta_enabled_flag: bool,
    /// Diff CU QP delta depth.
    pub diff_cu_qp_delta_depth: u8,
    /// CB QP offset.
    pub pps_cb_qp_offset: i8,
    /// CR QP offset.
    pub pps_cr_qp_offset: i8,
    /// Slice chroma QP offsets present.
    pub pps_slice_chroma_qp_offsets_present_flag: bool,
    /// Weighted prediction enabled.
    pub weighted_pred_flag: bool,
    /// Weighted biprediction enabled.
    pub weighted_bipred_flag: bool,
    /// Transquant bypass enabled.
    pub transquant_bypass_enabled_flag: bool,
    /// Tiles enabled.
    pub tiles_enabled_flag: bool,
    /// Entropy coding sync enabled (WPP).
    pub entropy_coding_sync_enabled_flag: bool,
    /// Tile configuration.
    pub tile_config: Option<TileConfig>,
    /// Loop filter across tiles enabled.
    pub loop_filter_across_tiles_enabled_flag: bool,
    /// Loop filter across slices enabled.
    pub pps_loop_filter_across_slices_enabled_flag: bool,
    /// Deblocking filter control present.
    pub deblocking_filter_control_present_flag: bool,
    /// Deblocking filter override enabled.
    pub deblocking_filter_override_enabled_flag: bool,
    /// Deblocking filter disabled.
    pub pps_deblocking_filter_disabled_flag: bool,
    /// Beta offset div 2.
    pub pps_beta_offset_div2: i8,
    /// TC offset div 2.
    pub pps_tc_offset_div2: i8,
    /// Scaling list data present.
    pub pps_scaling_list_data_present_flag: bool,
    /// scaling_list_data() of the PPS.
    #[serde(default)]
    pub scaling_list_data: Option<ScalingListData>,
    /// Lists modification present.
    pub lists_modification_present_flag: bool,
    /// Log2 parallel merge level.
    pub log2_parallel_merge_level_minus2: u8,
    /// Slice segment header extension present.
    pub slice_segment_header_extension_present_flag: bool,
    /// PPS extension present.
    pub pps_extension_present_flag: bool,
    /// PPS range extension flag.
    pub pps_range_extension_flag: bool,
    /// PPS multilayer extension flag.
    pub pps_multilayer_extension_flag: bool,
    /// PPS 3D extension flag.
    pub pps_3d_extension_flag: bool,
    /// PPS SCC extension flag.
    pub pps_scc_extension_flag: bool,
    /// pps_extension_4bits.
    #[serde(default)]
    pub pps_extension_4bits: u8,
    /// pps_range_extension(). None when absent.
    #[serde(default)]
    pub range: Option<PpsRangeExtension>,
    /// chroma_qp_offset_list_enabled_flag of pps_range_extension(): slice headers carry
    /// cu_chroma_qp_offset_enabled_flag.
    #[serde(default)]
    pub chroma_qp_offset_list_enabled_flag: bool,
    /// pps_multilayer_extension() (F.7.3.2.3.4). None when absent.
    #[serde(default)]
    pub multilayer: Option<PpsMultilayerExtension>,
    /// pps_3d_extension() (I.7.3.2.3.7). None when absent.
    #[serde(default)]
    pub three_d: Option<Pps3dExtension>,
    /// pps_scc_extension() (7.3.2.3.5). None when absent.
    #[serde(default)]
    pub scc: Option<PpsSccExtension>,
    /// pps_extension_data_flag: the bits up to the rbsp_stop_one_bit when pps_extension_4bits is
    /// not 0, not parsed.
    #[serde(default)]
    pub pps_extension_data_flag: Vec<bool>,
}

/// pps_range_extension() (7.3.2.3.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PpsRangeExtension {
    /// Coded when transform_skip_enabled_flag is 1, else 0.
    pub log2_max_transform_skip_block_size_minus2: u32,
    pub cross_component_prediction_enabled_flag: bool,
    pub chroma_qp_offset_list_enabled_flag: bool,
    /// The chroma QP offset list fields, coded when chroma_qp_offset_list_enabled_flag is 1.
    pub diff_cu_chroma_qp_offset_depth: u32,
    /// 0..=5.
    pub chroma_qp_offset_list_len_minus1: u32,
    /// cb_qp_offset_list[i] / cr_qp_offset_list[i], i in 0..=chroma_qp_offset_list_len_minus1.
    pub cb_qp_offset_list: Vec<i32>,
    pub cr_qp_offset_list: Vec<i32>,
    pub log2_sao_offset_scale_luma: u32,
    pub log2_sao_offset_scale_chroma: u32,
}

/// pps_multilayer_extension() (F.7.3.2.3.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PpsMultilayerExtension {
    pub poc_reset_info_present_flag: bool,
    pub pps_infer_scaling_list_flag: bool,
    /// 0..=62; 0 when pps_infer_scaling_list_flag is 0.
    pub pps_scaling_list_ref_layer_id: u8,
    /// One entry per i of num_ref_loc_offsets.
    pub ref_loc_offsets: Vec<RefLocOffset>,
    /// colour_mapping_table() when colour_mapping_enabled_flag is 1.
    pub colour_mapping_table: Option<ColourMappingTable>,
}

/// The i-th entry of the num_ref_loc_offsets loop of pps_multilayer_extension().
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RefLocOffset {
    /// ref_loc_offset_layer_id[i]: 0..=62.
    pub ref_loc_offset_layer_id: u8,
    /// scaled_ref_layer_left/top/right/bottom_offset (-2^14..=2^14 - 1) when
    /// scaled_ref_layer_offset_present_flag[i] is 1.
    pub scaled_ref_layer_offset: Option<[i32; 4]>,
    /// ref_region_left/top/right/bottom_offset (-2^14..=2^14 - 1) when
    /// ref_region_offset_present_flag[i] is 1.
    pub ref_region_offset: Option<[i32; 4]>,
    /// phase_hor_luma, phase_ver_luma (0..=31), phase_hor_chroma_plus8, phase_ver_chroma_plus8
    /// (0..=63) when resample_phase_set_present_flag[i] is 1.
    pub resample_phase_set: Option<[u32; 4]>,
}

/// colour_mapping_table() (F.7.3.2.3.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ColourMappingTable {
    /// cm_ref_layer_id[i] for i in 0..=num_cm_ref_layers_minus1 (0..=61).
    pub cm_ref_layer_id: Vec<u8>,
    /// 0..=1.
    pub cm_octant_depth: u8,
    /// 0..=3 - cm_octant_depth.
    pub cm_y_part_num_log2: u8,
    pub luma_bit_depth_cm_input_minus8: u8,
    pub chroma_bit_depth_cm_input_minus8: u8,
    pub luma_bit_depth_cm_output_minus8: u8,
    pub chroma_bit_depth_cm_output_minus8: u8,
    pub cm_res_quant_bits: u8,
    pub cm_delta_flc_bits_minus1: u8,
    /// Coded when cm_octant_depth is 1, else 0.
    pub cm_adapt_threshold_u_delta: i32,
    pub cm_adapt_threshold_v_delta: i32,
    /// split_octant_flag of the top octant (coded only when cm_octant_depth is 1; the octants
    /// below it are at the maximum depth and are never split).
    pub split_octant_flag: bool,
    /// The residuals with coded_res_flag 1, in coding order (F.7.3.2.3.6).
    pub coded_res: Vec<ColourMappingResidual>,
}

/// One coded_res_flag[idxShiftY][idxCb][idxCr][j] equal to 1 of colour_mapping_octants() and
/// the three colour components after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ColourMappingResidual {
    /// [idxShiftY, idxCb, idxCr].
    pub idx: [u32; 3],
    /// j: 0..=3.
    pub vertex: u8,
    /// res_coeff_q[..][c]: 0..=3.
    pub res_coeff_q: [u32; 3],
    /// res_coeff_r[..][c]: CMResLSBits bits (0 when CMResLSBits is 0).
    pub res_coeff_r: [u32; 3],
    /// res_coeff_s[..][c]: coded when res_coeff_q or res_coeff_r is not 0.
    pub res_coeff_s: [bool; 3],
}

/// pps_3d_extension() (I.7.3.2.3.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Pps3dExtension {
    pub dlts_present_flag: bool,
    /// 0..=62 (0 when dlts_present_flag is 0).
    pub pps_depth_layers_minus1: u8,
    /// 0..=8 (0 when dlts_present_flag is 0).
    pub pps_bit_depth_for_depth_layers_minus8: u8,
    /// One per i in 0..=pps_depth_layers_minus1; empty when dlts_present_flag is 0.
    pub dlts: Vec<DepthLookupTable>,
}

/// The i-th depth lookup table of pps_3d_extension().
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DepthLookupTable {
    pub dlt_flag: bool,
    pub dlt_pred_flag: bool,
    /// Coded when dlt_flag is 1 and dlt_pred_flag is 0, else 0.
    pub dlt_val_flags_present_flag: bool,
    /// The j with dlt_value_flag[i][j] equal to 1 (dlt_val_flags_present_flag 1), increasing.
    pub dlt_values: Vec<u32>,
    /// delta_dlt(i) (dlt_flag 1, dlt_val_flags_present_flag 0).
    pub delta_dlt: Option<DeltaDlt>,
}

/// delta_dlt(i) (I.7.3.2.3.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeltaDlt {
    pub num_val_delta_dlt: u32,
    /// Coded when num_val_delta_dlt > 1, else 0.
    pub max_diff: u32,
    /// min_diff_minus1 + 1: coded when num_val_delta_dlt > 2 and max_diff > 0, else equal to
    /// max_diff. 1..=max_diff when coded.
    pub min_diff: u32,
    /// Coded when num_val_delta_dlt > 0, else 0.
    pub delta_dlt_val0: u32,
    /// delta_val_diff_minus_min[k] for k in 1..num_val_delta_dlt (0..=max_diff - min_diff), when
    /// max_diff > min_diff; else empty.
    pub delta_val_diff_minus_min: Vec<u32>,
}

/// pps_scc_extension() (7.3.2.3.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PpsSccExtension {
    pub pps_curr_pic_ref_enabled_flag: bool,
    pub residual_adaptive_colour_transform_enabled_flag: bool,
    /// Slice headers carry slice_act_y/cb/cr_qp_offset.
    pub pps_slice_act_qp_offsets_present_flag: bool,
    /// PpsActQpOffsetY + 5: -7..=17.
    pub pps_act_y_qp_offset_plus5: i32,
    /// PpsActQpOffsetCb + 5: -7..=17.
    pub pps_act_cb_qp_offset_plus5: i32,
    /// PpsActQpOffsetCr + 3: -9..=15.
    pub pps_act_cr_qp_offset_plus3: i32,
    pub pps_palette_predictor_initializers_present_flag: bool,
    pub pps_num_palette_predictor_initializers: u32,
    pub monochrome_palette_flag: bool,
    pub luma_bit_depth_entry_minus8: u8,
    pub chroma_bit_depth_entry_minus8: u8,
    /// pps_palette_predictor_initializer[comp][i]: 1 component when monochrome_palette_flag,
    /// else 3.
    pub pps_palette_predictor_initializers: Vec<Vec<u32>>,
}

/// Tile configuration from PPS.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TileConfig {
    /// Number of tile columns minus 1.
    pub num_tile_columns_minus1: u16,
    /// Number of tile rows minus 1.
    pub num_tile_rows_minus1: u16,
    /// Uniform tile spacing.
    pub uniform_spacing_flag: bool,
    /// Column widths (in CTBs) if not uniform.
    pub column_width_minus1: Vec<u16>,
    /// Row heights (in CTBs) if not uniform.
    pub row_height_minus1: Vec<u16>,
}

impl TileConfig {
    /// Get number of tile columns.
    pub fn num_columns(&self) -> u16 {
        self.num_tile_columns_minus1 + 1
    }

    /// Get number of tile rows.
    pub fn num_rows(&self) -> u16 {
        self.num_tile_rows_minus1 + 1
    }

    /// Get total number of tiles.
    pub fn num_tiles(&self) -> u32 {
        self.num_columns() as u32 * self.num_rows() as u32
    }
}

impl Default for Pps {
    fn default() -> Self {
        Self {
            pps_pic_parameter_set_id: 0,
            pps_seq_parameter_set_id: 0,
            dependent_slice_segments_enabled_flag: false,
            output_flag_present_flag: false,
            num_extra_slice_header_bits: 0,
            sign_data_hiding_enabled_flag: false,
            cabac_init_present_flag: false,
            num_ref_idx_l0_default_active_minus1: 0,
            num_ref_idx_l1_default_active_minus1: 0,
            init_qp_minus26: 0,
            constrained_intra_pred_flag: false,
            transform_skip_enabled_flag: false,
            cu_qp_delta_enabled_flag: false,
            diff_cu_qp_delta_depth: 0,
            pps_cb_qp_offset: 0,
            pps_cr_qp_offset: 0,
            pps_slice_chroma_qp_offsets_present_flag: false,
            weighted_pred_flag: false,
            weighted_bipred_flag: false,
            transquant_bypass_enabled_flag: false,
            tiles_enabled_flag: false,
            entropy_coding_sync_enabled_flag: false,
            tile_config: None,
            loop_filter_across_tiles_enabled_flag: true,
            pps_loop_filter_across_slices_enabled_flag: false,
            deblocking_filter_control_present_flag: false,
            deblocking_filter_override_enabled_flag: false,
            pps_deblocking_filter_disabled_flag: false,
            pps_beta_offset_div2: 0,
            pps_tc_offset_div2: 0,
            pps_scaling_list_data_present_flag: false,
            scaling_list_data: None,
            lists_modification_present_flag: false,
            log2_parallel_merge_level_minus2: 0,
            slice_segment_header_extension_present_flag: false,
            pps_extension_present_flag: false,
            pps_range_extension_flag: false,
            pps_multilayer_extension_flag: false,
            pps_3d_extension_flag: false,
            pps_scc_extension_flag: false,
            pps_extension_4bits: 0,
            range: None,
            chroma_qp_offset_list_enabled_flag: false,
            multilayer: None,
            three_d: None,
            scc: None,
            pps_extension_data_flag: Vec::new(),
        }
    }
}

impl Pps {
    /// Get initial QP value (26 + init_qp_minus26).
    pub fn init_qp(&self) -> i8 {
        26 + self.init_qp_minus26
    }

    /// Check if tiles are used.
    pub fn has_tiles(&self) -> bool {
        self.tiles_enabled_flag && self.tile_config.is_some()
    }

    /// Get number of tiles if enabled.
    pub fn num_tiles(&self) -> Option<u32> {
        self.tile_config.as_ref().map(|tc| tc.num_tiles())
    }

    /// Check if WPP (Wavefront Parallel Processing) is enabled.
    pub fn wpp_enabled(&self) -> bool {
        self.entropy_coding_sync_enabled_flag
    }
}

/// Parse PPS from RBSP data.
#[allow(clippy::field_reassign_with_default)]
pub fn parse_pps(data: &[u8]) -> Result<Pps> {
    let mut reader = BitReader::new(data);
    let mut pps = Pps::default();

    // pps_pic_parameter_set_id (ue(v))
    pps.pps_pic_parameter_set_id = reader.read_ue()? as u8;

    // pps_seq_parameter_set_id (ue(v))
    pps.pps_seq_parameter_set_id = reader.read_ue()? as u8;

    // dependent_slice_segments_enabled_flag (1 bit)
    pps.dependent_slice_segments_enabled_flag = reader.read_bit()?;

    // output_flag_present_flag (1 bit)
    pps.output_flag_present_flag = reader.read_bit()?;

    // num_extra_slice_header_bits (3 bits)
    pps.num_extra_slice_header_bits = reader.read_bits(3)? as u8;

    // sign_data_hiding_enabled_flag (1 bit)
    pps.sign_data_hiding_enabled_flag = reader.read_bit()?;

    // cabac_init_present_flag (1 bit)
    pps.cabac_init_present_flag = reader.read_bit()?;

    // num_ref_idx_l0_default_active_minus1 (ue(v))
    pps.num_ref_idx_l0_default_active_minus1 = reader.read_ue()? as u8;

    // num_ref_idx_l1_default_active_minus1 (ue(v))
    pps.num_ref_idx_l1_default_active_minus1 = reader.read_ue()? as u8;

    // init_qp_minus26 (se(v))
    pps.init_qp_minus26 = reader.read_se()? as i8;

    // constrained_intra_pred_flag (1 bit)
    pps.constrained_intra_pred_flag = reader.read_bit()?;

    // transform_skip_enabled_flag (1 bit)
    pps.transform_skip_enabled_flag = reader.read_bit()?;

    // cu_qp_delta_enabled_flag (1 bit)
    pps.cu_qp_delta_enabled_flag = reader.read_bit()?;

    if pps.cu_qp_delta_enabled_flag {
        // diff_cu_qp_delta_depth (ue(v))
        pps.diff_cu_qp_delta_depth = reader.read_ue()? as u8;
    }

    // pps_cb_qp_offset (se(v))
    pps.pps_cb_qp_offset = reader.read_se()? as i8;

    // pps_cr_qp_offset (se(v))
    pps.pps_cr_qp_offset = reader.read_se()? as i8;

    // pps_slice_chroma_qp_offsets_present_flag (1 bit)
    pps.pps_slice_chroma_qp_offsets_present_flag = reader.read_bit()?;

    // weighted_pred_flag (1 bit)
    pps.weighted_pred_flag = reader.read_bit()?;

    // weighted_bipred_flag (1 bit)
    pps.weighted_bipred_flag = reader.read_bit()?;

    // transquant_bypass_enabled_flag (1 bit)
    pps.transquant_bypass_enabled_flag = reader.read_bit()?;

    // tiles_enabled_flag (1 bit)
    pps.tiles_enabled_flag = reader.read_bit()?;

    // entropy_coding_sync_enabled_flag (1 bit)
    pps.entropy_coding_sync_enabled_flag = reader.read_bit()?;

    if pps.tiles_enabled_flag {
        parse_tiles(&mut reader, &mut pps)?;
    }

    // pps_loop_filter_across_slices_enabled_flag (1 bit)
    pps.pps_loop_filter_across_slices_enabled_flag = reader.read_bit()?;

    // deblocking_filter_control_present_flag (1 bit)
    pps.deblocking_filter_control_present_flag = reader.read_bit()?;

    if pps.deblocking_filter_control_present_flag {
        // deblocking_filter_override_enabled_flag (1 bit)
        pps.deblocking_filter_override_enabled_flag = reader.read_bit()?;

        // pps_deblocking_filter_disabled_flag (1 bit)
        pps.pps_deblocking_filter_disabled_flag = reader.read_bit()?;

        if !pps.pps_deblocking_filter_disabled_flag {
            // pps_beta_offset_div2 (se(v))
            pps.pps_beta_offset_div2 = reader.read_se()? as i8;

            // pps_tc_offset_div2 (se(v))
            pps.pps_tc_offset_div2 = reader.read_se()? as i8;
        }
    }

    // pps_scaling_list_data_present_flag (1 bit)
    pps.pps_scaling_list_data_present_flag = reader.read_bit()?;

    if pps.pps_scaling_list_data_present_flag {
        pps.scaling_list_data = Some(parse_scaling_list_data(&mut reader)?);
    }

    // lists_modification_present_flag (1 bit)
    pps.lists_modification_present_flag = reader.read_bit()?;

    // log2_parallel_merge_level_minus2 (ue(v))
    pps.log2_parallel_merge_level_minus2 = reader.read_ue()? as u8;

    // slice_segment_header_extension_present_flag (1 bit)
    pps.slice_segment_header_extension_present_flag = reader.read_bit()?;

    // pps_extension_present_flag (1 bit)
    pps.pps_extension_present_flag = reader.read_bit()?;

    if pps.pps_extension_present_flag {
        parse_pps_extensions(&mut reader, &mut pps)?;
        if pps.pps_extension_4bits != 0 {
            pps.pps_extension_data_flag = read_extension_data_flags(&mut reader)?;
        }
    }

    reader.expect_rbsp_trailing_bits("PPS")?;

    Ok(pps)
}

/// The tile fields of the PPS (7.3.2.3.1, the `if( tiles_enabled_flag )` block):
/// num_tile_columns_minus1 through loop_filter_across_tiles_enabled_flag.
fn parse_tiles(reader: &mut BitReader, pps: &mut Pps) -> Result<()> {
    // num_tile_columns_minus1 (ue(v))
    let num_tile_columns_minus1 = reader.read_ue()? as u16;

    // num_tile_rows_minus1 (ue(v))
    let num_tile_rows_minus1 = reader.read_ue()? as u16;

    // uniform_spacing_flag (1 bit)
    let uniform_spacing_flag = reader.read_bit()?;

    let mut tile_config = TileConfig {
        num_tile_columns_minus1,
        num_tile_rows_minus1,
        uniform_spacing_flag,
        ..Default::default()
    };

    if !tile_config.uniform_spacing_flag {
        // column_width_minus1
        for _ in 0..tile_config.num_tile_columns_minus1 {
            tile_config
                .column_width_minus1
                .push(reader.read_ue()? as u16);
        }
        // row_height_minus1
        for _ in 0..tile_config.num_tile_rows_minus1 {
            tile_config.row_height_minus1.push(reader.read_ue()? as u16);
        }
    }

    // loop_filter_across_tiles_enabled_flag (1 bit)
    pps.loop_filter_across_tiles_enabled_flag = reader.read_bit()?;

    pps.tile_config = Some(tile_config);
    Ok(())
}

/// The PPS extension flags and the extensions they announce (7.3.2.3.1, the
/// `if( pps_extension_present_flag )` block): pps_range_extension(), pps_multilayer_extension(),
/// pps_3d_extension() and pps_scc_extension().
fn parse_pps_extensions(reader: &mut BitReader, pps: &mut Pps) -> Result<()> {
    // pps_range_extension_flag (1 bit)
    pps.pps_range_extension_flag = reader.read_bit()?;

    // pps_multilayer_extension_flag (1 bit)
    pps.pps_multilayer_extension_flag = reader.read_bit()?;

    // pps_3d_extension_flag (1 bit)
    pps.pps_3d_extension_flag = reader.read_bit()?;

    // pps_scc_extension_flag (1 bit)
    pps.pps_scc_extension_flag = reader.read_bit()?;

    pps.pps_extension_4bits = reader.read_bits(4)? as u8;

    if pps.pps_range_extension_flag {
        parse_pps_range_extension(reader, pps)?;
    }
    if pps.pps_multilayer_extension_flag {
        pps.multilayer = Some(parse_pps_multilayer_extension(reader)?);
    }
    if pps.pps_3d_extension_flag {
        pps.three_d = Some(parse_pps_3d_extension(reader)?);
    }
    if pps.pps_scc_extension_flag {
        pps.scc = Some(parse_pps_scc_extension(reader)?);
    }
    Ok(())
}

/// PaletteMaxPredictorSize is at most 128 (7.4.3.2.3), so pps_num_palette_predictor_initializers
/// (0..=PaletteMaxPredictorSize of the SPS, unknown here) is too.
const MAX_PPS_PALETTE_PREDICTOR_INITIALIZERS: u32 = 128;

/// Layer ids that a PPS can name: nuh_layer_id 63 is reserved and MaxLayersMinus1 is at most
/// 62 (F.7.4.3.1), so num_ref_loc_offsets (0..=vps_max_layers_minus1, F.7.4.3.3.4; the VPS is
/// not known here) and the layer ids are at most 62.
const MAX_LAYER_ID: u32 = 62;

/// pps_multilayer_extension() (F.7.3.2.3.4), ranges from F.7.4.3.3.4.
fn parse_pps_multilayer_extension(reader: &mut BitReader) -> Result<PpsMultilayerExtension> {
    let mut e = PpsMultilayerExtension {
        poc_reset_info_present_flag: reader.read_bit()?,
        pps_infer_scaling_list_flag: reader.read_bit()?,
        ..PpsMultilayerExtension::default()
    };
    if e.pps_infer_scaling_list_flag {
        e.pps_scaling_list_ref_layer_id =
            reader.read_u_at_most(6, "pps_scaling_list_ref_layer_id", MAX_LAYER_ID)? as u8;
    }
    let num_ref_loc_offsets = reader.read_ue_at_most("num_ref_loc_offsets", MAX_LAYER_ID)?;
    let offsets = |reader: &mut BitReader, name: &str| -> Result<[i32; 4]> {
        let mut v = [0; 4];
        for x in &mut v {
            *x = reader.read_se_in(name, -(1 << 14), (1 << 14) - 1)?;
        }
        Ok(v)
    };
    for _ in 0..num_ref_loc_offsets {
        let mut o = RefLocOffset {
            ref_loc_offset_layer_id: reader.read_u_at_most(
                6,
                "ref_loc_offset_layer_id",
                MAX_LAYER_ID,
            )? as u8,
            ..RefLocOffset::default()
        };
        if reader.read_bit()? {
            o.scaled_ref_layer_offset = Some(offsets(reader, "scaled_ref_layer_offset")?);
        }
        if reader.read_bit()? {
            o.ref_region_offset = Some(offsets(reader, "ref_region_offset")?);
        }
        if reader.read_bit()? {
            o.resample_phase_set = Some([
                reader.read_ue_at_most("phase_hor_luma", 31)?,
                reader.read_ue_at_most("phase_ver_luma", 31)?,
                reader.read_ue_at_most("phase_hor_chroma_plus8", 63)?,
                reader.read_ue_at_most("phase_ver_chroma_plus8", 63)?,
            ]);
        }
        e.ref_loc_offsets.push(o);
    }
    if reader.read_bit()? {
        e.colour_mapping_table = Some(parse_colour_mapping_table(reader)?);
    }
    Ok(e)
}

/// colour_mapping_table() (F.7.3.2.3.5), ranges from F.7.4.3.3.5.
fn parse_colour_mapping_table(reader: &mut BitReader) -> Result<ColourMappingTable> {
    let num_cm_ref_layers_minus1 = reader.read_ue_at_most("num_cm_ref_layers_minus1", 61)?;
    let mut t = ColourMappingTable {
        cm_ref_layer_id: (0..=num_cm_ref_layers_minus1)
            .map(|_| Ok(reader.read_bits(6)? as u8))
            .collect::<Result<_>>()?,
        ..ColourMappingTable::default()
    };
    t.cm_octant_depth = reader.read_u_at_most(2, "cm_octant_depth", 1)? as u8;
    t.cm_y_part_num_log2 =
        reader.read_u_at_most(2, "cm_y_part_num_log2", 3 - u32::from(t.cm_octant_depth))? as u8;
    t.luma_bit_depth_cm_input_minus8 =
        reader.read_ue_at_most("luma_bit_depth_cm_input_minus8", 8)? as u8;
    t.chroma_bit_depth_cm_input_minus8 =
        reader.read_ue_at_most("chroma_bit_depth_cm_input_minus8", 8)? as u8;
    t.luma_bit_depth_cm_output_minus8 =
        reader.read_ue_at_most("luma_bit_depth_cm_output_minus8", 8)? as u8;
    t.chroma_bit_depth_cm_output_minus8 =
        reader.read_ue_at_most("chroma_bit_depth_cm_output_minus8", 8)? as u8;
    t.cm_res_quant_bits = reader.read_bits(2)? as u8;
    t.cm_delta_flc_bits_minus1 = reader.read_bits(2)? as u8;
    if t.cm_octant_depth == 1 {
        t.cm_adapt_threshold_u_delta =
            reader.read_se_in("cm_adapt_threshold_u_delta", -32768, 32767)?;
        t.cm_adapt_threshold_v_delta =
            reader.read_se_in("cm_adapt_threshold_v_delta", -32768, 32767)?;
    }
    // colour_mapping_octants(0, 0, 0, 0, 1 << cm_octant_depth). cm_octant_depth <= 1, so only
    // the top octant can be split, into eight octants of length 1 at depth 1.
    let depth = u32::from(t.cm_octant_depth);
    t.split_octant_flag = depth > 0 && reader.read_bit()?;
    if t.split_octant_flag {
        let part_num_y = 1u32 << t.cm_y_part_num_log2;
        for k in 0..2 {
            for m in 0..2 {
                for n in 0..2 {
                    parse_colour_mapping_leaf(reader, &mut t, 1, [part_num_y * k, m, n])?;
                }
            }
        }
    } else {
        parse_colour_mapping_leaf(reader, &mut t, 0, [0, 0, 0])?;
    }
    Ok(t)
}

/// The residuals of an octant that is not split (the else branch of colour_mapping_octants(),
/// F.7.3.2.3.6), at depth `inp_depth` and index [idxY, idxCb, idxCr].
fn parse_colour_mapping_leaf(
    reader: &mut BitReader,
    t: &mut ColourMappingTable,
    inp_depth: u32,
    idx: [u32; 3],
) -> Result<()> {
    // CMResLSBits = Max(0, 10 + BitDepthCmInputY - BitDepthCmOutputY - cm_res_quant_bits -
    // (cm_delta_flc_bits_minus1 + 1)) (F.7.4.3.3.6)
    let res_ls_bits = (10 + i32::from(t.luma_bit_depth_cm_input_minus8)
        - i32::from(t.luma_bit_depth_cm_output_minus8)
        - i32::from(t.cm_res_quant_bits)
        - (i32::from(t.cm_delta_flc_bits_minus1) + 1))
        .max(0) as u8;
    let depth = u32::from(t.cm_octant_depth);
    for i in 0..(1u32 << t.cm_y_part_num_log2) {
        let idx_shift_y = idx[0] + (i << (depth - inp_depth));
        for j in 0..4u8 {
            if !reader.read_bit()? {
                continue;
            }
            let mut r = ColourMappingResidual {
                idx: [idx_shift_y, idx[1], idx[2]],
                vertex: j,
                ..ColourMappingResidual::default()
            };
            for c in 0..3 {
                r.res_coeff_q[c] = reader.read_ue_at_most("res_coeff_q", 3)?;
                r.res_coeff_r[c] = reader.read_bits(res_ls_bits)?;
                if r.res_coeff_q[c] != 0 || r.res_coeff_r[c] != 0 {
                    r.res_coeff_s[c] = reader.read_bit()?;
                }
            }
            t.coded_res.push(r);
        }
    }
    Ok(())
}

/// pps_3d_extension() (I.7.3.2.3.7), ranges from I.7.4.3.3.7.
fn parse_pps_3d_extension(reader: &mut BitReader) -> Result<Pps3dExtension> {
    let mut e = Pps3dExtension {
        dlts_present_flag: reader.read_bit()?,
        ..Pps3dExtension::default()
    };
    if !e.dlts_present_flag {
        return Ok(e);
    }
    e.pps_depth_layers_minus1 =
        reader.read_u_at_most(6, "pps_depth_layers_minus1", MAX_LAYER_ID)? as u8;
    e.pps_bit_depth_for_depth_layers_minus8 =
        reader.read_u_at_most(4, "pps_bit_depth_for_depth_layers_minus8", 8)? as u8;
    let bit_depth = e.pps_bit_depth_for_depth_layers_minus8 + 8;
    let depth_max_value = (1u32 << bit_depth) - 1;
    for _ in 0..=e.pps_depth_layers_minus1 {
        let mut d = DepthLookupTable {
            dlt_flag: reader.read_bit()?,
            ..DepthLookupTable::default()
        };
        if d.dlt_flag {
            d.dlt_pred_flag = reader.read_bit()?;
            if !d.dlt_pred_flag {
                d.dlt_val_flags_present_flag = reader.read_bit()?;
            }
            if d.dlt_val_flags_present_flag {
                for j in 0..=depth_max_value {
                    if reader.read_bit()? {
                        d.dlt_values.push(j);
                    }
                }
            } else {
                d.delta_dlt = Some(parse_delta_dlt(reader, bit_depth)?);
            }
        }
        e.dlts.push(d);
    }
    Ok(e)
}

/// delta_dlt(i) (I.7.3.2.3.8): the values are u(v) of `bit_depth` bits, min_diff_minus1 of
/// Ceil(Log2(max_diff + 1)) bits and delta_val_diff_minus_min of
/// Ceil(Log2(max_diff - min_diff + 1)) bits.
fn parse_delta_dlt(reader: &mut BitReader, bit_depth: u8) -> Result<DeltaDlt> {
    let mut d = DeltaDlt {
        num_val_delta_dlt: reader.read_bits(bit_depth)?,
        ..DeltaDlt::default()
    };
    if d.num_val_delta_dlt == 0 {
        return Ok(d);
    }
    if d.num_val_delta_dlt > 1 {
        d.max_diff = reader.read_bits(bit_depth)?;
    }
    // min_diff_minus1 is inferred equal to max_diff - 1 when not present
    d.min_diff = d.max_diff;
    if d.num_val_delta_dlt > 2 && d.max_diff > 0 {
        let minus1 = reader.read_bits(crate::slice::ceil_log2(d.max_diff + 1))?;
        // MinDiff <= MaxDiff: min_diff_minus1 0..=max_diff - 1
        if minus1 >= d.max_diff {
            return Err(HevcError::InvalidData(format!(
                "min_diff_minus1 {} not below max_diff {}",
                minus1, d.max_diff
            )));
        }
        d.min_diff = minus1 + 1;
    }
    d.delta_dlt_val0 = reader.read_bits(bit_depth)?;
    if d.max_diff > d.min_diff {
        let range = d.max_diff - d.min_diff;
        let bits = crate::slice::ceil_log2(range + 1);
        for _ in 1..d.num_val_delta_dlt {
            let v = reader.read_bits(bits)?;
            if v > range {
                return Err(HevcError::InvalidData(format!(
                    "delta_val_diff_minus_min {} exceeds max_diff - min_diff {}",
                    v, range
                )));
            }
            d.delta_val_diff_minus_min.push(v);
        }
    }
    Ok(d)
}

/// pps_scc_extension() (7.3.2.3.5), ranges from 7.4.3.3.3.
fn parse_pps_scc_extension(reader: &mut BitReader) -> Result<PpsSccExtension> {
    let mut e = PpsSccExtension {
        pps_curr_pic_ref_enabled_flag: reader.read_bit()?,
        residual_adaptive_colour_transform_enabled_flag: reader.read_bit()?,
        ..PpsSccExtension::default()
    };
    if e.residual_adaptive_colour_transform_enabled_flag {
        e.pps_slice_act_qp_offsets_present_flag = reader.read_bit()?;
        // PpsActQpOffsetY / Cb / Cr: -12..=12
        e.pps_act_y_qp_offset_plus5 = reader.read_se_in("pps_act_y_qp_offset_plus5", -7, 17)?;
        e.pps_act_cb_qp_offset_plus5 = reader.read_se_in("pps_act_cb_qp_offset_plus5", -7, 17)?;
        e.pps_act_cr_qp_offset_plus3 = reader.read_se_in("pps_act_cr_qp_offset_plus3", -9, 15)?;
    }
    e.pps_palette_predictor_initializers_present_flag = reader.read_bit()?;
    if e.pps_palette_predictor_initializers_present_flag {
        e.pps_num_palette_predictor_initializers = reader.read_ue_at_most(
            "pps_num_palette_predictor_initializers",
            MAX_PPS_PALETTE_PREDICTOR_INITIALIZERS,
        )?;
        if e.pps_num_palette_predictor_initializers > 0 {
            e.monochrome_palette_flag = reader.read_bit()?;
            // equal to bit_depth_luma_minus8 / bit_depth_chroma_minus8: 0..=8
            e.luma_bit_depth_entry_minus8 =
                reader.read_ue_at_most("luma_bit_depth_entry_minus8", 8)? as u8;
            if !e.monochrome_palette_flag {
                e.chroma_bit_depth_entry_minus8 =
                    reader.read_ue_at_most("chroma_bit_depth_entry_minus8", 8)? as u8;
            }
            let comps = if e.monochrome_palette_flag { 1 } else { 3 };
            for comp in 0..comps {
                let bits = 8 + if comp == 0 {
                    e.luma_bit_depth_entry_minus8
                } else {
                    e.chroma_bit_depth_entry_minus8
                };
                let values = (0..e.pps_num_palette_predictor_initializers)
                    .map(|_| reader.read_bits(bits))
                    .collect::<Result<Vec<_>>>()?;
                e.pps_palette_predictor_initializers.push(values);
            }
        }
    }
    Ok(e)
}

/// pps_range_extension() (7.3.2.3.2).
fn parse_pps_range_extension(reader: &mut BitReader, pps: &mut Pps) -> Result<()> {
    let mut e = PpsRangeExtension::default();
    if pps.transform_skip_enabled_flag {
        e.log2_max_transform_skip_block_size_minus2 = reader.read_ue()?;
    }
    e.cross_component_prediction_enabled_flag = reader.read_bit()?;
    e.chroma_qp_offset_list_enabled_flag = reader.read_bit()?;
    if e.chroma_qp_offset_list_enabled_flag {
        e.diff_cu_chroma_qp_offset_depth = reader.read_ue()?;
        e.chroma_qp_offset_list_len_minus1 = reader.read_ue()?;
        if e.chroma_qp_offset_list_len_minus1 > 5 {
            return Err(HevcError::InvalidData(format!(
                "chroma_qp_offset_list_len_minus1 {} exceeds maximum 5",
                e.chroma_qp_offset_list_len_minus1
            )));
        }
        for _ in 0..=e.chroma_qp_offset_list_len_minus1 {
            e.cb_qp_offset_list.push(reader.read_se()?);
            e.cr_qp_offset_list.push(reader.read_se()?);
        }
    }
    e.log2_sao_offset_scale_luma = reader.read_ue()?;
    e.log2_sao_offset_scale_chroma = reader.read_ue()?;
    pps.chroma_qp_offset_list_enabled_flag = e.chroma_qp_offset_list_enabled_flag;
    pps.range = Some(e);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pps_defaults() {
        let pps = Pps::default();
        assert_eq!(pps.init_qp(), 26);
        assert!(!pps.has_tiles());
        assert!(!pps.wpp_enabled());
    }

    #[test]
    fn test_tile_config() {
        let tile_config = TileConfig {
            num_tile_columns_minus1: 3,
            num_tile_rows_minus1: 2,
            ..Default::default()
        };

        assert_eq!(tile_config.num_columns(), 4);
        assert_eq!(tile_config.num_rows(), 3);
        assert_eq!(tile_config.num_tiles(), 12);
    }
}
