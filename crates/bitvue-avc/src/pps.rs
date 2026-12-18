//! H.264/AVC Picture Parameter Set (PPS) parsing.

use crate::bitreader::BitReader;
use crate::error::{AvcError, Result};
use crate::sps::parse_scaling_lists;
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// Picture Parameter Set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pps {
    /// pic_parameter_set_id
    pub pic_parameter_set_id: u8,
    /// seq_parameter_set_id
    pub seq_parameter_set_id: u8,
    /// entropy_coding_mode_flag (0=CAVLC, 1=CABAC)
    pub entropy_coding_mode_flag: bool,
    /// bottom_field_pic_order_in_frame_present_flag
    pub bottom_field_pic_order_in_frame_present_flag: bool,
    /// num_slice_groups_minus1
    pub num_slice_groups_minus1: u32,
    /// slice_group_map_type
    pub slice_group_map_type: u32,
    /// num_ref_idx_l0_default_active_minus1
    pub num_ref_idx_l0_default_active_minus1: u32,
    /// num_ref_idx_l1_default_active_minus1
    pub num_ref_idx_l1_default_active_minus1: u32,
    /// weighted_pred_flag
    pub weighted_pred_flag: bool,
    /// weighted_bipred_idc
    pub weighted_bipred_idc: u8,
    /// pic_init_qp_minus26
    pub pic_init_qp_minus26: i32,
    /// pic_init_qs_minus26
    pub pic_init_qs_minus26: i32,
    /// chroma_qp_index_offset
    pub chroma_qp_index_offset: i32,
    /// deblocking_filter_control_present_flag
    pub deblocking_filter_control_present_flag: bool,
    /// constrained_intra_pred_flag
    pub constrained_intra_pred_flag: bool,
    /// redundant_pic_cnt_present_flag
    pub redundant_pic_cnt_present_flag: bool,
    /// transform_8x8_mode_flag (high profile)
    pub transform_8x8_mode_flag: bool,
    /// pic_scaling_matrix_present_flag
    pub pic_scaling_matrix_present_flag: bool,
    /// The scaling lists of pic_scaling_matrix_present_flag: None where
    /// pic_scaling_list_present_flag[i] is 0, else the delta_scale values as coded
    /// (7.3.2.1.1.1). Empty without pic_scaling_matrix_present_flag.
    #[serde(default)]
    pub pic_scaling_lists: Vec<Option<Vec<i32>>>,
    /// second_chroma_qp_index_offset
    pub second_chroma_qp_index_offset: i32,
}

impl Pps {
    /// Check if CABAC is used.
    pub fn is_cabac(&self) -> bool {
        self.entropy_coding_mode_flag
    }

    /// Get initial QP.
    ///
    /// Saturating: `parse_pps` keeps the field in range, but the struct's fields are public and can
    /// be set to anything, and this helper must not panic on such a value.
    pub fn initial_qp(&self) -> i32 {
        26i32.saturating_add(self.pic_init_qp_minus26)
    }
}

/// pic_init_qp_minus26 is -(26 + QpBdOffsetY)..=25 (7.4.2.2). QpBdOffsetY = 6 * bit_depth_luma_minus8
/// comes from the SPS, which may arrive after the PPS, so the PPS is held to the widest bound:
/// bit_depth_luma_minus8 <= 6 (7.4.2.1.1, `MAX_BIT_DEPTH_MINUS8` in sps.rs) gives QpBdOffsetY <= 36.
/// The per-SPS bound is enforced on SliceQPY when a slice header is parsed.
const PIC_INIT_QP_MINUS26_RANGE: RangeInclusive<i32> = -(26 + 36)..=25;
/// pic_init_qs_minus26 (7.4.2.2).
const PIC_INIT_QS_MINUS26_RANGE: RangeInclusive<i32> = -26..=25;
/// chroma_qp_index_offset and second_chroma_qp_index_offset (7.4.2.2).
const CHROMA_QP_INDEX_OFFSET_RANGE: RangeInclusive<i32> = -12..=12;

/// Read an se(v) and reject it with `InvalidPps` when it falls outside `range`.
fn read_se_in(reader: &mut BitReader, name: &str, range: RangeInclusive<i32>) -> Result<i32> {
    let value = reader.read_se()?;
    if !range.contains(&value) {
        return Err(AvcError::InvalidPps(format!(
            "{} {} outside {}..={}",
            name,
            value,
            range.start(),
            range.end()
        )));
    }
    Ok(value)
}

/// Upper bound of num_ref_idx_l0/l1_default_active_minus1 (7.4.2.2) and of the slice header
/// num_ref_idx_l0/l1_active_minus1 (7.4.3, 31 for a field, 15 for a frame).
pub(crate) const MAX_NUM_REF_IDX_ACTIVE_MINUS1: u32 = 31;

/// Read a num_ref_idx_lX_default_active_minus1 ue(v) and reject it with `InvalidPps` above
/// `MAX_NUM_REF_IDX_ACTIVE_MINUS1`.
fn read_num_ref_idx_minus1(reader: &mut BitReader, name: &str) -> Result<u32> {
    let value = reader.read_ue()?;
    if value > MAX_NUM_REF_IDX_ACTIVE_MINUS1 {
        return Err(AvcError::InvalidPps(format!(
            "{} {} exceeds maximum {}",
            name, value, MAX_NUM_REF_IDX_ACTIVE_MINUS1
        )));
    }
    Ok(value)
}

/// The slice group map of a PPS with num_slice_groups_minus1 > 0 (7.3.2.2, from
/// slice_group_map_type to the last slice_group_id): read past, keeping slice_group_map_type.
fn skip_slice_group_map(reader: &mut BitReader, num_slice_groups_minus1: u32) -> Result<u32> {
    let slice_group_map_type = reader.read_ue()?;

    match slice_group_map_type {
        0 => {
            for _ in 0..=num_slice_groups_minus1 {
                let _run_length_minus1 = reader.read_ue()?;
            }
        }
        2 => {
            for _ in 0..num_slice_groups_minus1 {
                let _top_left = reader.read_ue()?;
                let _bottom_right = reader.read_ue()?;
            }
        }
        3..=5 => {
            let _slice_group_change_direction_flag = reader.read_flag()?;
            let _slice_group_change_rate_minus1 = reader.read_ue()?;
        }
        6 => {
            let pic_size_in_map_units_minus1 = reader.read_ue()?;

            // SECURITY: Validate pic_size_in_map_units_minus1 to prevent excessive loops
            // This should be bounded by picture dimensions, but we add a safety limit
            const MAX_PIC_SIZE_IN_MAP_UNITS_MINUS1: u32 = 1_000_000; // ~1M entries max
            if pic_size_in_map_units_minus1 > MAX_PIC_SIZE_IN_MAP_UNITS_MINUS1 {
                return Err(AvcError::InvalidPps(format!(
                    "pic_size_in_map_units_minus1 {} exceeds maximum {}",
                    pic_size_in_map_units_minus1, MAX_PIC_SIZE_IN_MAP_UNITS_MINUS1
                )));
            }

            let bits = ((num_slice_groups_minus1 + 1) as f64).log2().ceil() as u8;
            for _ in 0..=pic_size_in_map_units_minus1 {
                let _slice_group_id = reader.read_bits(bits)?;
            }
        }
        _ => {}
    }

    Ok(slice_group_map_type)
}

/// Parse PPS from NAL unit payload.
pub fn parse_pps(data: &[u8]) -> Result<Pps> {
    let mut reader = BitReader::new(data);

    let pic_parameter_set_id = reader.read_ue()? as u8;
    let seq_parameter_set_id = reader.read_ue()? as u8;
    let entropy_coding_mode_flag = reader.read_flag()?;
    let bottom_field_pic_order_in_frame_present_flag = reader.read_flag()?;

    let num_slice_groups_minus1 = reader.read_ue()?;

    // SECURITY: Validate num_slice_groups_minus1 to prevent excessive loops
    // H.264 spec allows 0-7 (1-8 slice groups), but we limit to prevent DoS
    const MAX_NUM_SLICE_GROUPS_MINUS1: u32 = 7; // Maximum per H.264 spec
    if num_slice_groups_minus1 > MAX_NUM_SLICE_GROUPS_MINUS1 {
        return Err(AvcError::InvalidPps(format!(
            "num_slice_groups_minus1 {} exceeds maximum {}",
            num_slice_groups_minus1, MAX_NUM_SLICE_GROUPS_MINUS1
        )));
    }

    let slice_group_map_type = if num_slice_groups_minus1 > 0 {
        skip_slice_group_map(&mut reader, num_slice_groups_minus1)?
    } else {
        0
    };

    let num_ref_idx_l0_default_active_minus1 =
        read_num_ref_idx_minus1(&mut reader, "num_ref_idx_l0_default_active_minus1")?;
    let num_ref_idx_l1_default_active_minus1 =
        read_num_ref_idx_minus1(&mut reader, "num_ref_idx_l1_default_active_minus1")?;
    let weighted_pred_flag = reader.read_flag()?;
    let weighted_bipred_idc = reader.read_bits(2)? as u8;
    let pic_init_qp_minus26 = read_se_in(
        &mut reader,
        "pic_init_qp_minus26",
        PIC_INIT_QP_MINUS26_RANGE,
    )?;
    let pic_init_qs_minus26 = read_se_in(
        &mut reader,
        "pic_init_qs_minus26",
        PIC_INIT_QS_MINUS26_RANGE,
    )?;
    let chroma_qp_index_offset = read_se_in(
        &mut reader,
        "chroma_qp_index_offset",
        CHROMA_QP_INDEX_OFFSET_RANGE,
    )?;
    let deblocking_filter_control_present_flag = reader.read_flag()?;
    let constrained_intra_pred_flag = reader.read_flag()?;
    let redundant_pic_cnt_present_flag = reader.read_flag()?;

    // Extended syntax for high profiles
    let mut transform_8x8_mode_flag = false;
    let mut pic_scaling_matrix_present_flag = false;
    let mut pic_scaling_lists = Vec::new();
    let mut second_chroma_qp_index_offset = chroma_qp_index_offset;

    if reader.more_rbsp_data() {
        transform_8x8_mode_flag = reader.read_flag()?;
        pic_scaling_matrix_present_flag = reader.read_flag()?;

        if pic_scaling_matrix_present_flag {
            // 6 + 2 lists with the 8x8 transform; 4:4:4 has 6 + 6 (#1025)
            let num_lists = 6 + if transform_8x8_mode_flag { 2 } else { 0 };
            pic_scaling_lists = parse_scaling_lists(&mut reader, num_lists, AvcError::InvalidPps)?;
        }

        second_chroma_qp_index_offset = read_se_in(
            &mut reader,
            "second_chroma_qp_index_offset",
            CHROMA_QP_INDEX_OFFSET_RANGE,
        )?;
    }

    reader.expect_rbsp_trailing_bits("PPS", AvcError::InvalidPps)?;

    Ok(Pps {
        pic_parameter_set_id,
        seq_parameter_set_id,
        entropy_coding_mode_flag,
        bottom_field_pic_order_in_frame_present_flag,
        num_slice_groups_minus1,
        slice_group_map_type,
        num_ref_idx_l0_default_active_minus1,
        num_ref_idx_l1_default_active_minus1,
        weighted_pred_flag,
        weighted_bipred_idc,
        pic_init_qp_minus26,
        pic_init_qs_minus26,
        chroma_qp_index_offset,
        deblocking_filter_control_present_flag,
        constrained_intra_pred_flag,
        redundant_pic_cnt_present_flag,
        transform_8x8_mode_flag,
        pic_scaling_matrix_present_flag,
        pic_scaling_lists,
        second_chroma_qp_index_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pps_initial_qp() {
        let pps = Pps {
            pic_parameter_set_id: 0,
            seq_parameter_set_id: 0,
            entropy_coding_mode_flag: true,
            bottom_field_pic_order_in_frame_present_flag: false,
            num_slice_groups_minus1: 0,
            slice_group_map_type: 0,
            num_ref_idx_l0_default_active_minus1: 0,
            num_ref_idx_l1_default_active_minus1: 0,
            weighted_pred_flag: false,
            weighted_bipred_idc: 0,
            pic_init_qp_minus26: 0,
            pic_init_qs_minus26: 0,
            chroma_qp_index_offset: 0,
            deblocking_filter_control_present_flag: true,
            constrained_intra_pred_flag: false,
            redundant_pic_cnt_present_flag: false,
            transform_8x8_mode_flag: false,
            pic_scaling_matrix_present_flag: false,
            pic_scaling_lists: Vec::new(),
            second_chroma_qp_index_offset: 0,
        };

        assert_eq!(pps.initial_qp(), 26);
        assert!(pps.is_cabac());
    }
}
