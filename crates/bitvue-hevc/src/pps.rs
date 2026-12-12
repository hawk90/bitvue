//! HEVC Picture Parameter Set (PPS) parsing.
//!
//! PPS contains picture-level parameters referenced by slice headers.
//! It is defined in ITU-T H.265 Section 7.3.2.3.

use crate::bitreader::BitReader;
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
    /// chroma_qp_offset_list_enabled_flag of pps_range_extension(): slice headers carry
    /// cu_chroma_qp_offset_enabled_flag.
    #[serde(default)]
    pub chroma_qp_offset_list_enabled_flag: bool,
    /// pps_scc_extension() (7.3.2.3.5). None when absent, or when a pps_multilayer_extension()
    /// or pps_3d_extension() comes before it (neither is parsed, so it cannot be found).
    #[serde(default)]
    pub scc: Option<PpsSccExtension>,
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
            chroma_qp_offset_list_enabled_flag: false,
            scc: None,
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
        // pps_range_extension_flag (1 bit)
        pps.pps_range_extension_flag = reader.read_bit()?;

        // pps_multilayer_extension_flag (1 bit)
        pps.pps_multilayer_extension_flag = reader.read_bit()?;

        // pps_3d_extension_flag (1 bit)
        pps.pps_3d_extension_flag = reader.read_bit()?;

        // pps_scc_extension_flag (1 bit)
        pps.pps_scc_extension_flag = reader.read_bit()?;

        // Skip extension bits (4 bits)
        let _ = reader.read_bits(4)?;

        if pps.pps_range_extension_flag {
            parse_pps_range_extension(&mut reader, &mut pps)?;
        }
        if pps.pps_scc_extension_flag
            && !pps.pps_multilayer_extension_flag
            && !pps.pps_3d_extension_flag
        {
            pps.scc = Some(parse_pps_scc_extension(&mut reader)?);
        }
    }

    Ok(pps)
}

/// PaletteMaxPredictorSize is at most 128 (7.4.3.2.3), so pps_num_palette_predictor_initializers
/// (0..=PaletteMaxPredictorSize of the SPS, unknown here) is too.
const MAX_PPS_PALETTE_PREDICTOR_INITIALIZERS: u32 = 128;

fn read_se_in(reader: &mut BitReader, name: &str, min: i32, max: i32) -> Result<i32> {
    let v = reader.read_se()?;
    if v < min || v > max {
        return Err(HevcError::InvalidData(format!(
            "{} {} outside {}..={}",
            name, v, min, max
        )));
    }
    Ok(v)
}

fn read_ue_at_most(reader: &mut BitReader, name: &str, max: u32) -> Result<u32> {
    let v = reader.read_ue()?;
    if v > max {
        return Err(HevcError::InvalidData(format!(
            "{} {} exceeds maximum {}",
            name, v, max
        )));
    }
    Ok(v)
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
        e.pps_act_y_qp_offset_plus5 = read_se_in(reader, "pps_act_y_qp_offset_plus5", -7, 17)?;
        e.pps_act_cb_qp_offset_plus5 = read_se_in(reader, "pps_act_cb_qp_offset_plus5", -7, 17)?;
        e.pps_act_cr_qp_offset_plus3 = read_se_in(reader, "pps_act_cr_qp_offset_plus3", -9, 15)?;
    }
    e.pps_palette_predictor_initializers_present_flag = reader.read_bit()?;
    if e.pps_palette_predictor_initializers_present_flag {
        e.pps_num_palette_predictor_initializers = read_ue_at_most(
            reader,
            "pps_num_palette_predictor_initializers",
            MAX_PPS_PALETTE_PREDICTOR_INITIALIZERS,
        )?;
        if e.pps_num_palette_predictor_initializers > 0 {
            e.monochrome_palette_flag = reader.read_bit()?;
            // equal to bit_depth_luma_minus8 / bit_depth_chroma_minus8: 0..=8
            e.luma_bit_depth_entry_minus8 =
                read_ue_at_most(reader, "luma_bit_depth_entry_minus8", 8)? as u8;
            if !e.monochrome_palette_flag {
                e.chroma_bit_depth_entry_minus8 =
                    read_ue_at_most(reader, "chroma_bit_depth_entry_minus8", 8)? as u8;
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

/// pps_range_extension() (7.3.2.3.2), up to the fields a slice header depends on.
fn parse_pps_range_extension(reader: &mut BitReader, pps: &mut Pps) -> Result<()> {
    if pps.transform_skip_enabled_flag {
        let _log2_max_transform_skip_block_size_minus2 = reader.read_ue()?;
    }
    let _cross_component_prediction_enabled_flag = reader.read_bit()?;
    pps.chroma_qp_offset_list_enabled_flag = reader.read_bit()?;
    if pps.chroma_qp_offset_list_enabled_flag {
        let _diff_cu_chroma_qp_offset_depth = reader.read_ue()?;
        let len_minus1 = reader.read_ue()?;
        if len_minus1 > 5 {
            return Err(HevcError::InvalidData(format!(
                "chroma_qp_offset_list_len_minus1 {} exceeds maximum 5",
                len_minus1
            )));
        }
        for _ in 0..=len_minus1 {
            let _cb_qp_offset_list = reader.read_se()?;
            let _cr_qp_offset_list = reader.read_se()?;
        }
    }
    let _log2_sao_offset_scale_luma = reader.read_ue()?;
    let _log2_sao_offset_scale_chroma = reader.read_ue()?;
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
