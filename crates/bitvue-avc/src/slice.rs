//! H.264/AVC Slice header parsing.

use crate::bitreader::BitReader;
use crate::error::{AvcError, Result};
use crate::nal::NalUnitType;
use crate::pps::{Pps, MAX_NUM_REF_IDX_ACTIVE_MINUS1};
use crate::sps::Sps;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Slice type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SliceType {
    /// P slice (predictive)
    P = 0,
    /// B slice (bi-predictive)
    B = 1,
    /// I slice (intra)
    I = 2,
    /// SP slice (switching P)
    Sp = 3,
    /// SI slice (switching I)
    Si = 4,
}

impl SliceType {
    /// Create from raw value.
    pub fn from_u32(value: u32) -> Self {
        match value % 5 {
            0 => SliceType::P,
            1 => SliceType::B,
            2 => SliceType::I,
            3 => SliceType::Sp,
            4 => SliceType::Si,
            _ => SliceType::P,
        }
    }

    /// Check if this is an I slice.
    pub fn is_intra(&self) -> bool {
        matches!(self, SliceType::I | SliceType::Si)
    }

    /// Check if this is a B slice.
    pub fn is_b(&self) -> bool {
        matches!(self, SliceType::B)
    }

    /// Check if this is a P slice.
    pub fn is_p(&self) -> bool {
        matches!(self, SliceType::P | SliceType::Sp)
    }

    /// Get name.
    pub fn name(&self) -> &'static str {
        match self {
            SliceType::P => "P",
            SliceType::B => "B",
            SliceType::I => "I",
            SliceType::Sp => "SP",
            SliceType::Si => "SI",
        }
    }
}

/// Reference picture list modification.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RefPicListModification {
    /// modification_of_pic_nums_idc values
    pub modifications: Vec<(u32, u32)>, // (idc, value)
}

/// Decoded reference picture marking.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DecRefPicMarking {
    /// no_output_of_prior_pics_flag
    pub no_output_of_prior_pics_flag: bool,
    /// long_term_reference_flag
    pub long_term_reference_flag: bool,
    /// adaptive_ref_pic_marking_mode_flag
    pub adaptive_ref_pic_marking_mode_flag: bool,
    /// Memory management control operations: (memory_management_control_operation,
    /// difference_of_pic_nums_minus1 (1, 3), then long_term_pic_num (2), long_term_frame_idx
    /// (3, 6) or max_long_term_frame_idx_plus1 (4)).
    pub mmco_operations: Vec<(u32, u32, u32)>,
}

/// The weights of one reference index in a pred_weight_table() list (7.3.3.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredWeight {
    /// luma_weight_lX_flag
    pub luma_weight_flag: bool,
    /// luma_weight_lX (if luma_weight_lX_flag)
    pub luma_weight: i32,
    /// luma_offset_lX (if luma_weight_lX_flag)
    pub luma_offset: i32,
    /// chroma_weight_lX_flag (if ChromaArrayType != 0)
    pub chroma_weight_flag: bool,
    /// chroma_weight_lX[j] (if chroma_weight_lX_flag)
    pub chroma_weight: [i32; 2],
    /// chroma_offset_lX[j] (if chroma_weight_lX_flag)
    pub chroma_offset: [i32; 2],
}

/// pred_weight_table() (7.3.3.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredWeightTable {
    /// luma_log2_weight_denom
    pub luma_log2_weight_denom: u32,
    /// chroma_log2_weight_denom (if ChromaArrayType != 0)
    pub chroma_log2_weight_denom: u32,
    /// List 0 weights, num_ref_idx_l0_active_minus1 + 1 entries.
    pub l0: Vec<PredWeight>,
    /// List 1 weights (B slices), num_ref_idx_l1_active_minus1 + 1 entries.
    pub l1: Vec<PredWeight>,
}

/// Slice header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliceHeader {
    /// first_mb_in_slice
    pub first_mb_in_slice: u32,
    /// slice_type
    pub slice_type: SliceType,
    /// slice_type as coded, 0..=9: 5..=9 also say every slice of the picture has this type
    /// (7.4.3).
    #[serde(default)]
    pub slice_type_raw: u32,
    /// pic_parameter_set_id
    pub pic_parameter_set_id: u8,
    /// colour_plane_id (if separate_colour_plane_flag)
    pub colour_plane_id: u8,
    /// frame_num
    pub frame_num: u32,
    /// field_pic_flag
    pub field_pic_flag: bool,
    /// bottom_field_flag
    pub bottom_field_flag: bool,
    /// idr_pic_id (for IDR slices)
    pub idr_pic_id: u32,
    /// pic_order_cnt_lsb (for poc_type == 0)
    pub pic_order_cnt_lsb: u32,
    /// delta_pic_order_cnt_bottom
    pub delta_pic_order_cnt_bottom: i32,
    /// delta_pic_order_cnt[2]
    pub delta_pic_order_cnt: [i32; 2],
    /// redundant_pic_cnt
    pub redundant_pic_cnt: u32,
    /// direct_spatial_mv_pred_flag (B slices)
    pub direct_spatial_mv_pred_flag: bool,
    /// num_ref_idx_active_override_flag
    pub num_ref_idx_active_override_flag: bool,
    /// num_ref_idx_l0_active_minus1
    pub num_ref_idx_l0_active_minus1: u32,
    /// num_ref_idx_l1_active_minus1
    pub num_ref_idx_l1_active_minus1: u32,
    /// ref_pic_list_modification_flag_l0
    pub ref_pic_list_modification_flag_l0: bool,
    /// ref_pic_list_modification_flag_l1
    pub ref_pic_list_modification_flag_l1: bool,
    /// Reference picture list modification L0
    pub ref_pic_list_modification_l0: RefPicListModification,
    /// Reference picture list modification L1
    pub ref_pic_list_modification_l1: RefPicListModification,
    /// pred_weight_table(), when the slice has one (7.3.3).
    #[serde(default)]
    pub pred_weight_table: Option<PredWeightTable>,
    /// Decoded reference picture marking
    pub dec_ref_pic_marking: DecRefPicMarking,
    /// cabac_init_idc
    pub cabac_init_idc: u32,
    /// slice_qp_delta
    pub slice_qp_delta: i32,
    /// sp_for_switch_flag
    pub sp_for_switch_flag: bool,
    /// slice_qs_delta
    pub slice_qs_delta: i32,
    /// disable_deblocking_filter_idc
    pub disable_deblocking_filter_idc: u32,
    /// slice_alpha_c0_offset_div2
    pub slice_alpha_c0_offset_div2: i32,
    /// slice_beta_offset_div2
    pub slice_beta_offset_div2: i32,
    /// slice_group_change_cycle
    pub slice_group_change_cycle: u32,
}

impl SliceHeader {
    /// Get slice QP (SliceQPY).
    ///
    /// Saturating: the parser rejects a SliceQPY outside -QpBdOffsetY..=51, but `SliceHeader` and
    /// `Pps` have public fields and this helper must not panic on hand-built values.
    pub fn qp(&self, pps: &Pps) -> i32 {
        26i32
            .saturating_add(pps.pic_init_qp_minus26)
            .saturating_add(self.slice_qp_delta)
    }

    /// Check if this is the first slice in picture.
    pub fn is_first_slice(&self) -> bool {
        self.first_mb_in_slice == 0
    }
}

/// Parse slice header from raw bytes.
pub fn parse_slice_header(
    data: &[u8],
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_type: NalUnitType,
    nal_ref_idc: u8,
) -> Result<SliceHeader> {
    let mut reader = BitReader::new(data);
    parse_slice_header_reader(&mut reader, sps_map, pps_map, nal_type, nal_ref_idc)
}

/// Parse slice header from an existing BitReader, leaving the reader positioned
/// immediately after the slice header (i.e., at the start of slice_data()).
pub fn parse_slice_header_reader(
    reader: &mut BitReader<'_>,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_type: NalUnitType,
    nal_ref_idc: u8,
) -> Result<SliceHeader> {
    let first_mb_in_slice = reader.read_ue()?;
    let slice_type_raw = reader.read_ue()?;
    let slice_type = SliceType::from_u32(slice_type_raw);
    let pic_parameter_set_id = reader.read_ue()? as u8;

    let pps = pps_map.get(&pic_parameter_set_id).ok_or_else(|| {
        AvcError::MissingParameterSet(format!("PPS {} not found", pic_parameter_set_id))
    })?;

    let sps = sps_map.get(&pps.seq_parameter_set_id).ok_or_else(|| {
        AvcError::MissingParameterSet(format!("SPS {} not found", pps.seq_parameter_set_id))
    })?;

    let mut colour_plane_id = 0;
    if sps.separate_colour_plane_flag {
        colour_plane_id = reader.read_bits(2)? as u8;
    }

    let frame_num_bits = sps.log2_max_frame_num_minus4 + 4;
    let frame_num = reader.read_bits(frame_num_bits)?;

    let mut field_pic_flag = false;
    let mut bottom_field_flag = false;

    if !sps.frame_mbs_only_flag {
        field_pic_flag = reader.read_flag()?;
        if field_pic_flag {
            bottom_field_flag = reader.read_flag()?;
        }
    }

    let mut idr_pic_id = 0;
    if nal_type == NalUnitType::IdrSlice {
        idr_pic_id = reader.read_ue()?;
    }

    let (pic_order_cnt_lsb, delta_pic_order_cnt_bottom, delta_pic_order_cnt) =
        read_pic_order_cnt_fields(reader, sps, pps, field_pic_flag)?;

    let mut redundant_pic_cnt = 0;
    if pps.redundant_pic_cnt_present_flag {
        redundant_pic_cnt = reader.read_ue()?;
    }

    let mut direct_spatial_mv_pred_flag = false;
    if slice_type.is_b() {
        direct_spatial_mv_pred_flag = reader.read_flag()?;
    }

    let mut num_ref_idx_active_override_flag = false;
    let mut num_ref_idx_l0_active_minus1 = pps.num_ref_idx_l0_default_active_minus1;
    let mut num_ref_idx_l1_active_minus1 = pps.num_ref_idx_l1_default_active_minus1;

    if slice_type.is_p() || slice_type.is_b() {
        num_ref_idx_active_override_flag = reader.read_flag()?;
        if num_ref_idx_active_override_flag {
            num_ref_idx_l0_active_minus1 =
                read_num_ref_idx_active_minus1(reader, "num_ref_idx_l0_active_minus1")?;
            if slice_type.is_b() {
                num_ref_idx_l1_active_minus1 =
                    read_num_ref_idx_active_minus1(reader, "num_ref_idx_l1_active_minus1")?;
            }
        }
    }

    // Reference picture list modification
    let mut ref_pic_list_modification_flag_l0 = false;
    let mut ref_pic_list_modification_flag_l1 = false;
    let mut ref_pic_list_modification_l0 = RefPicListModification::default();
    let mut ref_pic_list_modification_l1 = RefPicListModification::default();

    if !slice_type.is_intra() {
        ref_pic_list_modification_flag_l0 = reader.read_flag()?;
        if ref_pic_list_modification_flag_l0 {
            ref_pic_list_modification_l0 = parse_ref_pic_list_modification(reader)?;
        }
    }

    if slice_type.is_b() {
        ref_pic_list_modification_flag_l1 = reader.read_flag()?;
        if ref_pic_list_modification_flag_l1 {
            ref_pic_list_modification_l1 = parse_ref_pic_list_modification(reader)?;
        }
    }

    // Pred weight table
    let mut pred_weight_table = None;
    if (pps.weighted_pred_flag && (slice_type.is_p() || matches!(slice_type, SliceType::Sp)))
        || (pps.weighted_bipred_idc == 1 && slice_type.is_b())
    {
        pred_weight_table = Some(parse_pred_weight_table(
            reader,
            slice_type,
            num_ref_idx_l0_active_minus1,
            num_ref_idx_l1_active_minus1,
            sps,
        )?);
    }

    // Dec ref pic marking
    let mut dec_ref_pic_marking = DecRefPicMarking::default();
    if nal_ref_idc != 0 {
        dec_ref_pic_marking = parse_dec_ref_pic_marking(reader, nal_type)?;
    }

    let mut cabac_init_idc = 0;
    if pps.entropy_coding_mode_flag && !slice_type.is_intra() {
        cabac_init_idc = reader.read_ue()?;
    }

    let slice_qp_delta = reader.read_se()?;
    // SliceQPY = 26 + pic_init_qp_minus26 + slice_qp_delta must lie in -QpBdOffsetY..=51 (7.4.3).
    // i64 so a hand-built Pps with an out-of-range pic_init_qp_minus26 cannot overflow here either.
    let slice_qp = 26 + pps.pic_init_qp_minus26 as i64 + slice_qp_delta as i64;
    let qp_bd_offset_y = 6 * sps.bit_depth_luma_minus8 as i64;
    if !(-qp_bd_offset_y..=51).contains(&slice_qp) {
        return Err(AvcError::InvalidSliceHeader(format!(
            "slice_qp_delta {} gives SliceQPY {} outside {}..=51",
            slice_qp_delta, slice_qp, -qp_bd_offset_y
        )));
    }

    let mut sp_for_switch_flag = false;
    let mut slice_qs_delta = 0;
    if matches!(slice_type, SliceType::Sp | SliceType::Si) {
        if matches!(slice_type, SliceType::Sp) {
            sp_for_switch_flag = reader.read_flag()?;
        }
        slice_qs_delta = reader.read_se()?;
    }

    let (disable_deblocking_filter_idc, slice_alpha_c0_offset_div2, slice_beta_offset_div2) =
        read_deblocking_filter_fields(reader, pps)?;

    let slice_group_change_cycle = read_slice_group_change_cycle(reader, sps, pps)?;

    Ok(SliceHeader {
        first_mb_in_slice,
        slice_type,
        slice_type_raw,
        pic_parameter_set_id,
        colour_plane_id,
        frame_num,
        field_pic_flag,
        bottom_field_flag,
        idr_pic_id,
        pic_order_cnt_lsb,
        delta_pic_order_cnt_bottom,
        delta_pic_order_cnt,
        redundant_pic_cnt,
        direct_spatial_mv_pred_flag,
        num_ref_idx_active_override_flag,
        num_ref_idx_l0_active_minus1,
        num_ref_idx_l1_active_minus1,
        ref_pic_list_modification_flag_l0,
        ref_pic_list_modification_flag_l1,
        ref_pic_list_modification_l0,
        ref_pic_list_modification_l1,
        pred_weight_table,
        dec_ref_pic_marking,
        cabac_init_idc,
        slice_qp_delta,
        sp_for_switch_flag,
        slice_qs_delta,
        disable_deblocking_filter_idc,
        slice_alpha_c0_offset_div2,
        slice_beta_offset_div2,
        slice_group_change_cycle,
    })
}

/// pic_order_cnt_lsb, delta_pic_order_cnt_bottom and delta_pic_order_cnt[0..2] (7.3.3), 0 where
/// absent.
fn read_pic_order_cnt_fields(
    reader: &mut BitReader,
    sps: &Sps,
    pps: &Pps,
    field_pic_flag: bool,
) -> Result<(u32, i32, [i32; 2])> {
    let mut pic_order_cnt_lsb = 0;
    let mut delta_pic_order_cnt_bottom = 0;
    let mut delta_pic_order_cnt = [0i32; 2];

    match sps.pic_order_cnt_type {
        0 => {
            let poc_lsb_bits = sps.log2_max_pic_order_cnt_lsb_minus4 + 4;
            pic_order_cnt_lsb = reader.read_bits(poc_lsb_bits)?;

            if pps.bottom_field_pic_order_in_frame_present_flag && !field_pic_flag {
                delta_pic_order_cnt_bottom = reader.read_se()?;
            }
        }
        1 if !sps.delta_pic_order_always_zero_flag => {
            delta_pic_order_cnt[0] = reader.read_se()?;

            if pps.bottom_field_pic_order_in_frame_present_flag && !field_pic_flag {
                delta_pic_order_cnt[1] = reader.read_se()?;
            }
        }
        _ => {}
    }

    Ok((
        pic_order_cnt_lsb,
        delta_pic_order_cnt_bottom,
        delta_pic_order_cnt,
    ))
}

/// disable_deblocking_filter_idc, slice_alpha_c0_offset_div2 and slice_beta_offset_div2
/// (7.3.3), 0 where absent.
fn read_deblocking_filter_fields(reader: &mut BitReader, pps: &Pps) -> Result<(u32, i32, i32)> {
    let mut disable_deblocking_filter_idc = 0;
    let mut slice_alpha_c0_offset_div2 = 0;
    let mut slice_beta_offset_div2 = 0;

    if pps.deblocking_filter_control_present_flag {
        disable_deblocking_filter_idc = reader.read_ue()?;
        if disable_deblocking_filter_idc != 1 {
            slice_alpha_c0_offset_div2 = reader.read_se()?;
            slice_beta_offset_div2 = reader.read_se()?;
        }
    }

    Ok((
        disable_deblocking_filter_idc,
        slice_alpha_c0_offset_div2,
        slice_beta_offset_div2,
    ))
}

/// slice_group_change_cycle (7.3.3): present with slice groups of slice_group_map_type 3 to 5,
/// 0 otherwise. Its length is ceil(log2(PicSizeInMapUnits)) + 1 bits here, not the 7.4.3
/// length (#1024).
fn read_slice_group_change_cycle(reader: &mut BitReader, sps: &Sps, pps: &Pps) -> Result<u32> {
    if pps.num_slice_groups_minus1 > 0
        && pps.slice_group_map_type >= 3
        && pps.slice_group_map_type <= 5
    {
        // Calculate number of bits needed
        let pic_size_in_map_units =
            (sps.pic_width_in_mbs_minus1 + 1) * (sps.pic_height_in_map_units_minus1 + 1);
        let bits = ((pic_size_in_map_units as f64).log2().ceil() + 1.0) as u8;
        return reader.read_bits(bits);
    }
    Ok(0)
}

/// The header of a slice data partition A (nal_unit_type 2, 7.3.2.9.1
/// slice_data_partition_a_layer_rbsp): slice_header() then slice_id ue(v). A partition A is never
/// part of an IDR picture (IdrPicFlag 0, 7.4.1.2.4), so its header has no idr_pic_id and its
/// dec_ref_pic_marking is the non-IDR one.
pub fn parse_partition_a_header(
    data: &[u8],
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_ref_idc: u8,
) -> Result<(SliceHeader, u32)> {
    let mut reader = BitReader::new(data);
    parse_partition_a_header_reader(&mut reader, sps_map, pps_map, nal_ref_idc)
}

/// [`parse_partition_a_header`] from an existing BitReader, leaving it at the start of the
/// partition's slice_data().
pub fn parse_partition_a_header_reader(
    reader: &mut BitReader<'_>,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_ref_idc: u8,
) -> Result<(SliceHeader, u32)> {
    let header = parse_slice_header_reader(
        reader,
        sps_map,
        pps_map,
        NalUnitType::SliceDataA,
        nal_ref_idc,
    )?;
    let slice_id = reader.read_ue()?;
    Ok((header, slice_id))
}

/// The syntax elements in front of slice_data() in a slice data partition B or C
/// (nal_unit_type 3, 4; 7.3.2.9.2, 7.3.2.9.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionHeader {
    /// slice_id: the slice whose partition A has the same slice_id (7.4.2.8).
    pub slice_id: u32,
    /// colour_plane_id (if separate_colour_plane_flag), else 0.
    pub colour_plane_id: u8,
    /// redundant_pic_cnt (if redundant_pic_cnt_present_flag), else 0.
    pub redundant_pic_cnt: u32,
}

/// slice_id of a slice data partition B or C: its first syntax element, read without parameter
/// sets.
pub fn parse_partition_slice_id(data: &[u8]) -> Result<u32> {
    BitReader::new(data).read_ue()
}

/// The header of a slice data partition B or C, read with the SPS and PPS of the partition A of
/// the same slice (7.3.2.9.2: colour_plane_id is present when the SPS has
/// separate_colour_plane_flag, redundant_pic_cnt when the PPS has redundant_pic_cnt_present_flag).
pub fn parse_partition_bc_header(data: &[u8], sps: &Sps, pps: &Pps) -> Result<PartitionHeader> {
    let mut reader = BitReader::new(data);
    let slice_id = reader.read_ue()?;
    let colour_plane_id = if sps.separate_colour_plane_flag {
        reader.read_bits(2)? as u8
    } else {
        0
    };
    let redundant_pic_cnt = if pps.redundant_pic_cnt_present_flag {
        reader.read_ue()?
    } else {
        0
    };
    Ok(PartitionHeader {
        slice_id,
        colour_plane_id,
        redundant_pic_cnt,
    })
}

/// Parse reference picture list modification.
fn parse_ref_pic_list_modification(reader: &mut BitReader) -> Result<RefPicListModification> {
    // SECURITY: Limit number of modifications to prevent DoS via unbounded loops
    const MAX_MODIFICATIONS: usize = 1000; // Reasonable limit for ref pic list modifications
    let mut modifications = Vec::with_capacity(MAX_MODIFICATIONS.min(16));

    loop {
        if modifications.len() >= MAX_MODIFICATIONS {
            return Err(AvcError::InvalidSliceHeader(
                "Reference picture list modifications exceeded maximum".to_string(),
            ));
        }

        let modification_of_pic_nums_idc = reader.read_ue()?;
        if modification_of_pic_nums_idc == 3 {
            break;
        }

        let value = match modification_of_pic_nums_idc {
            0 | 1 => reader.read_ue()?, // abs_diff_pic_num_minus1
            2 => reader.read_ue()?,     // long_term_pic_num
            _ => break,
        };

        modifications.push((modification_of_pic_nums_idc, value));
    }

    Ok(RefPicListModification { modifications })
}

/// Parse decoded reference picture marking.
fn parse_dec_ref_pic_marking(
    reader: &mut BitReader,
    nal_type: NalUnitType,
) -> Result<DecRefPicMarking> {
    let mut marking = DecRefPicMarking::default();

    if nal_type == NalUnitType::IdrSlice {
        marking.no_output_of_prior_pics_flag = reader.read_flag()?;
        marking.long_term_reference_flag = reader.read_flag()?;
    } else {
        marking.adaptive_ref_pic_marking_mode_flag = reader.read_flag()?;

        if marking.adaptive_ref_pic_marking_mode_flag {
            // SECURITY: Limit number of MMCO operations to prevent DoS via unbounded loops
            const MAX_MMCO_OPERATIONS: usize = 1000; // Reasonable limit for MMCO operations
            let mut mmco_count = 0;

            loop {
                if mmco_count >= MAX_MMCO_OPERATIONS {
                    return Err(AvcError::InvalidSliceHeader(
                        "MMCO operations exceeded maximum".to_string(),
                    ));
                }
                mmco_count += 1;

                let memory_management_control_operation = reader.read_ue()?;
                if memory_management_control_operation == 0 {
                    break;
                }

                let mut diff_of_pic_nums = 0;
                let mut long_term_idx = 0;

                match memory_management_control_operation {
                    1 | 3 => {
                        diff_of_pic_nums = reader.read_ue()?;
                    }
                    2 => {
                        long_term_idx = reader.read_ue()?;
                    }
                    4 => {
                        // max_long_term_frame_idx_plus1
                        long_term_idx = reader.read_ue()?;
                    }
                    6 => {
                        long_term_idx = reader.read_ue()?;
                    }
                    _ => {}
                }

                if memory_management_control_operation == 3 {
                    long_term_idx = reader.read_ue()?;
                }

                marking.mmco_operations.push((
                    memory_management_control_operation,
                    diff_of_pic_nums,
                    long_term_idx,
                ));
            }
        }
    }

    Ok(marking)
}

/// Read a num_ref_idx_lX_active_minus1 ue(v) and reject it above 31 (7.4.3).
fn read_num_ref_idx_active_minus1(reader: &mut BitReader, name: &str) -> Result<u32> {
    let value = reader.read_ue()?;
    if value > MAX_NUM_REF_IDX_ACTIVE_MINUS1 {
        return Err(AvcError::InvalidSliceHeader(format!(
            "{} {} exceeds maximum {}",
            name, value, MAX_NUM_REF_IDX_ACTIVE_MINUS1
        )));
    }
    Ok(value)
}

/// pred_weight_table() (7.3.3.2).
fn parse_pred_weight_table(
    reader: &mut BitReader,
    slice_type: SliceType,
    num_ref_idx_l0_active_minus1: u32,
    num_ref_idx_l1_active_minus1: u32,
    sps: &Sps,
) -> Result<PredWeightTable> {
    let mut table = PredWeightTable {
        luma_log2_weight_denom: reader.read_ue()?,
        ..PredWeightTable::default()
    };

    // 7.3.3.2 has chroma entries when ChromaArrayType != 0; separate_colour_plane_flag is not
    // looked at (#1103).
    let chroma = sps.chroma_format_idc != crate::sps::ChromaFormat::Monochrome;
    if chroma {
        table.chroma_log2_weight_denom = reader.read_ue()?;
    }

    table.l0 = parse_weight_entries(reader, num_ref_idx_l0_active_minus1, chroma)?;
    if slice_type.is_b() {
        table.l1 = parse_weight_entries(reader, num_ref_idx_l1_active_minus1, chroma)?;
    }

    Ok(table)
}

/// The luma (and with `chroma` the chroma) weight entries of one reference picture list, for
/// each of its num_ref_idx_lX_active_minus1 + 1 entries.
fn parse_weight_entries(
    reader: &mut BitReader,
    num_ref_idx_active_minus1: u32,
    chroma: bool,
) -> Result<Vec<PredWeight>> {
    // Capped: a hand-built Pps can hold any num_ref_idx_lX_default_active_minus1.
    let mut entries = Vec::with_capacity(num_ref_idx_active_minus1.min(31) as usize + 1);
    for _ in 0..=num_ref_idx_active_minus1 {
        let mut e = PredWeight {
            luma_weight_flag: reader.read_flag()?,
            ..PredWeight::default()
        };
        if e.luma_weight_flag {
            e.luma_weight = reader.read_se()?;
            e.luma_offset = reader.read_se()?;
        }

        if chroma {
            e.chroma_weight_flag = reader.read_flag()?;
            if e.chroma_weight_flag {
                for j in 0..2 {
                    e.chroma_weight[j] = reader.read_se()?;
                    e.chroma_offset[j] = reader.read_se()?;
                }
            }
        }
        entries.push(e);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slice_type() {
        assert_eq!(SliceType::from_u32(0), SliceType::P);
        assert_eq!(SliceType::from_u32(1), SliceType::B);
        assert_eq!(SliceType::from_u32(2), SliceType::I);
        assert_eq!(SliceType::from_u32(5), SliceType::P); // Mod 5
        assert_eq!(SliceType::from_u32(7), SliceType::I); // Mod 5

        assert!(SliceType::I.is_intra());
        assert!(SliceType::B.is_b());
        assert!(SliceType::P.is_p());
    }
}
