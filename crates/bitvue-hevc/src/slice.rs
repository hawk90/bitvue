//! HEVC Slice Header parsing.
//!
//! Slice header contains per-slice parameters.
//! It is defined in ITU-T H.265 Section 7.3.6.

use crate::bitreader::BitReader;
use crate::error::{HevcError, Result};
use crate::nal::NalUnitType;
use crate::pps::Pps;
use crate::sps::Sps;
use crate::st_ref_pic_set::{parse_st_ref_pic_set, ShortTermRefPicSet};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// HEVC slice type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SliceType {
    /// B slice (bi-directional prediction).
    B = 0,
    /// P slice (uni-directional prediction).
    P = 1,
    /// I slice (intra prediction only).
    I = 2,
}

impl SliceType {
    /// Create from raw value.
    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::B),
            1 => Some(Self::P),
            2 => Some(Self::I),
            _ => None,
        }
    }

    /// Check if this is an intra slice.
    pub fn is_intra(&self) -> bool {
        matches!(self, Self::I)
    }

    /// Check if this slice uses inter prediction.
    pub fn is_inter(&self) -> bool {
        matches!(self, Self::B | Self::P)
    }

    /// Get human-readable name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::B => "B",
            Self::P => "P",
            Self::I => "I",
        }
    }

    /// Get human-readable name (alias for compatibility).
    pub fn as_str(&self) -> &'static str {
        self.name()
    }
}

/// Reference picture list modification.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RefPicListModification {
    /// List 0 modification flag.
    pub ref_pic_list_modification_flag_l0: bool,
    /// List 0 modification indices.
    pub list_entry_l0: Vec<u8>,
    /// List 1 modification flag.
    pub ref_pic_list_modification_flag_l1: bool,
    /// List 1 modification indices.
    pub list_entry_l1: Vec<u8>,
}

/// Prediction weight table for weighted prediction.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PredWeightTable {
    /// Luma log2 weight denominator.
    pub luma_log2_weight_denom: u8,
    /// Delta chroma log2 weight denominator.
    pub delta_chroma_log2_weight_denom: i8,
    /// luma_weight_l0_flag[i] (false where not coded).
    #[serde(default)]
    pub luma_weight_l0_flag: Vec<bool>,
    /// chroma_weight_l0_flag[i] (false where not coded, all false when ChromaArrayType is 0).
    #[serde(default)]
    pub chroma_weight_l0_flag: Vec<bool>,
    /// luma_weight_l1_flag[i] (B slices).
    #[serde(default)]
    pub luma_weight_l1_flag: Vec<bool>,
    /// chroma_weight_l1_flag[i] (B slices).
    #[serde(default)]
    pub chroma_weight_l1_flag: Vec<bool>,
    /// Luma weights for L0.
    pub luma_weight_l0: Vec<i16>,
    /// Luma offsets for L0.
    pub luma_offset_l0: Vec<i16>,
    /// Chroma weights for L0.
    pub chroma_weight_l0: Vec<[i16; 2]>,
    /// Chroma offsets for L0 (delta_chroma_offset_l0: -4 * WpOffsetHalfRangeC..=, up to 2^17
    /// in magnitude with high_precision_offsets_enabled_flag).
    pub chroma_offset_l0: Vec<[i32; 2]>,
    /// Luma weights for L1.
    pub luma_weight_l1: Vec<i16>,
    /// Luma offsets for L1.
    pub luma_offset_l1: Vec<i16>,
    /// Chroma weights for L1.
    pub chroma_weight_l1: Vec<[i16; 2]>,
    /// Chroma offsets for L1 (delta_chroma_offset_l1: -4 * WpOffsetHalfRangeC..=, up to 2^17
    /// in magnitude with high_precision_offsets_enabled_flag).
    pub chroma_offset_l1: Vec<[i32; 2]>,
}

/// Where an entry of RefPicList0 / RefPicList1 comes from (8.3.4): the i-th picture of
/// RefPicSetStCurrBefore, RefPicSetStCurrAfter or RefPicSetLtCurr (8.3.2), or the current
/// picture itself (pps_curr_pic_ref_enabled_flag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefPicListEntry {
    StCurrBefore(u8),
    StCurrAfter(u8),
    LtCurr(u8),
    CurrPic,
}

/// HEVC Slice Header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliceHeader {
    /// First slice segment in picture.
    pub first_slice_segment_in_pic_flag: bool,
    /// No output of prior pictures (for IRAP).
    pub no_output_of_prior_pics_flag: bool,
    /// Referenced PPS ID.
    pub slice_pic_parameter_set_id: u8,
    /// Dependent slice segment flag.
    pub dependent_slice_segment_flag: bool,
    /// Slice segment address.
    pub slice_segment_address: u32,
    /// Slice type (B, P, I).
    pub slice_type: SliceType,
    /// slice_reserved_flag[i], i in 0..num_extra_slice_header_bits.
    #[serde(default)]
    pub slice_reserved_flag: Vec<bool>,
    /// Picture output flag.
    pub pic_output_flag: bool,
    /// Colour plane ID (for separate colour planes).
    pub colour_plane_id: u8,
    /// Picture order count LSB.
    pub slice_pic_order_cnt_lsb: u32,
    /// Short-term reference picture set SPS flag.
    pub short_term_ref_pic_set_sps_flag: bool,
    /// Short-term reference picture set index.
    pub short_term_ref_pic_set_idx: u8,
    /// Number of long-term SPS pictures.
    pub num_long_term_sps: u8,
    /// Number of long-term pictures.
    pub num_long_term_pics: u8,
    /// Slice temporal MVP enabled.
    pub slice_temporal_mvp_enabled_flag: bool,
    /// Slice SAO luma flag.
    pub slice_sao_luma_flag: bool,
    /// Slice SAO chroma flag.
    pub slice_sao_chroma_flag: bool,
    /// num_ref_idx_active_override_flag (P and B slices).
    #[serde(default)]
    pub num_ref_idx_active_override_flag: bool,
    /// Number of reference pictures in list 0 active.
    pub num_ref_idx_l0_active_minus1: u8,
    /// Number of reference pictures in list 1 active.
    pub num_ref_idx_l1_active_minus1: u8,
    /// Reference picture list modification.
    pub ref_pic_list_modification: Option<RefPicListModification>,
    /// MVP L0 flag.
    pub mvd_l1_zero_flag: bool,
    /// CABAC init flag.
    pub cabac_init_flag: bool,
    /// Collocated from L0 flag.
    pub collocated_from_l0_flag: bool,
    /// Collocated reference index.
    pub collocated_ref_idx: u8,
    /// Prediction weight table.
    pub pred_weight_table: Option<PredWeightTable>,
    /// Five minus max num merge cand.
    pub five_minus_max_num_merge_cand: u8,
    /// use_integer_mv_flag: read when motion_vector_resolution_control_idc is 2, else inferred
    /// equal to it (7.4.7.1).
    pub use_integer_mv_flag: bool,
    /// Slice QP delta.
    pub slice_qp_delta: i8,
    /// Slice CB QP offset.
    pub slice_cb_qp_offset: i8,
    /// Slice CR QP offset.
    pub slice_cr_qp_offset: i8,
    /// slice_act_y_qp_offset (pps_slice_act_qp_offsets_present_flag); PpsActQpOffsetY plus it is
    /// in -12..=12. 0 when absent.
    #[serde(default)]
    pub slice_act_y_qp_offset: i8,
    /// slice_act_cb_qp_offset, like slice_act_y_qp_offset.
    #[serde(default)]
    pub slice_act_cb_qp_offset: i8,
    /// slice_act_cr_qp_offset, like slice_act_y_qp_offset.
    #[serde(default)]
    pub slice_act_cr_qp_offset: i8,
    /// CU chroma QP offset enabled.
    pub cu_chroma_qp_offset_enabled_flag: bool,
    /// Deblocking filter override flag.
    pub deblocking_filter_override_flag: bool,
    /// Slice deblocking filter disabled.
    pub slice_deblocking_filter_disabled_flag: bool,
    /// Slice beta offset div 2.
    pub slice_beta_offset_div2: i8,
    /// Slice TC offset div 2.
    pub slice_tc_offset_div2: i8,
    /// Slice loop filter across slices enabled.
    pub slice_loop_filter_across_slices_enabled_flag: bool,
    /// Number of entry point offsets.
    pub num_entry_point_offsets: u32,
    /// offset_len_minus1 (coded when num_entry_point_offsets > 0).
    #[serde(default)]
    pub offset_len_minus1: u8,
    /// Entry point offset minus 1.
    pub entry_point_offset_minus1: Vec<u32>,
    /// st_ref_pic_set(num_short_term_ref_pic_sets) coded in the slice header
    /// (short_term_ref_pic_set_sps_flag 0).
    #[serde(default)]
    pub st_ref_pic_set: Option<ShortTermRefPicSet>,
    /// lt_idx_sps[i] for the num_long_term_sps long-term pictures taken from the SPS.
    #[serde(default)]
    pub lt_idx_sps: Vec<u8>,
    /// PocLsbLt[i] for all num_long_term_sps + num_long_term_pics long-term pictures.
    #[serde(default)]
    pub poc_lsb_lt: Vec<u32>,
    /// UsedByCurrPicLt[i].
    #[serde(default)]
    pub used_by_curr_pic_lt: Vec<bool>,
    /// delta_poc_msb_present_flag[i].
    #[serde(default)]
    pub delta_poc_msb_present_flag: Vec<bool>,
    /// delta_poc_msb_cycle_lt[i] (0 where not present).
    #[serde(default)]
    pub delta_poc_msb_cycle_lt: Vec<u32>,
    /// NumPicTotalCurr (7-55): pictures of the RPS used by the current picture.
    #[serde(default)]
    pub num_pic_total_curr: u32,
    /// slice_segment_header_extension_length.
    #[serde(default)]
    pub slice_segment_header_extension_length: u32,
    /// slice_segment_header_extension_data_byte[i].
    #[serde(default)]
    pub slice_segment_header_extension_data_byte: Vec<u8>,
}

impl Default for SliceHeader {
    fn default() -> Self {
        Self {
            first_slice_segment_in_pic_flag: true,
            no_output_of_prior_pics_flag: false,
            slice_pic_parameter_set_id: 0,
            dependent_slice_segment_flag: false,
            slice_segment_address: 0,
            slice_type: SliceType::I,
            slice_reserved_flag: Vec::new(),
            pic_output_flag: true,
            colour_plane_id: 0,
            slice_pic_order_cnt_lsb: 0,
            short_term_ref_pic_set_sps_flag: false,
            short_term_ref_pic_set_idx: 0,
            num_long_term_sps: 0,
            num_long_term_pics: 0,
            slice_temporal_mvp_enabled_flag: false,
            slice_sao_luma_flag: false,
            slice_sao_chroma_flag: false,
            num_ref_idx_active_override_flag: false,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            ref_pic_list_modification: None,
            mvd_l1_zero_flag: false,
            cabac_init_flag: false,
            collocated_from_l0_flag: true,
            collocated_ref_idx: 0,
            pred_weight_table: None,
            five_minus_max_num_merge_cand: 0,
            use_integer_mv_flag: false,
            slice_qp_delta: 0,
            slice_cb_qp_offset: 0,
            slice_cr_qp_offset: 0,
            slice_act_y_qp_offset: 0,
            slice_act_cb_qp_offset: 0,
            slice_act_cr_qp_offset: 0,
            cu_chroma_qp_offset_enabled_flag: false,
            deblocking_filter_override_flag: false,
            slice_deblocking_filter_disabled_flag: false,
            slice_beta_offset_div2: 0,
            slice_tc_offset_div2: 0,
            slice_loop_filter_across_slices_enabled_flag: false,
            num_entry_point_offsets: 0,
            offset_len_minus1: 0,
            entry_point_offset_minus1: Vec::new(),
            st_ref_pic_set: None,
            lt_idx_sps: Vec::new(),
            poc_lsb_lt: Vec::new(),
            used_by_curr_pic_lt: Vec::new(),
            delta_poc_msb_present_flag: Vec::new(),
            delta_poc_msb_cycle_lt: Vec::new(),
            num_pic_total_curr: 0,
            slice_segment_header_extension_length: 0,
            slice_segment_header_extension_data_byte: Vec::new(),
        }
    }
}

impl SliceHeader {
    /// Get slice QP value.
    pub fn qp(&self, pps: &Pps) -> i8 {
        26 + pps.init_qp_minus26 + self.slice_qp_delta
    }

    /// Get maximum number of merge candidates.
    pub fn max_num_merge_cand(&self) -> u8 {
        5 - self.five_minus_max_num_merge_cand
    }

    /// Check if this is an intra slice.
    pub fn is_intra(&self) -> bool {
        self.slice_type.is_intra()
    }

    /// Check if this slice uses inter prediction.
    pub fn is_inter(&self) -> bool {
        self.slice_type.is_inter()
    }

    /// Get number of active references in L0.
    pub fn num_ref_idx_l0_active(&self) -> u8 {
        self.num_ref_idx_l0_active_minus1 + 1
    }

    /// Get number of active references in L1.
    pub fn num_ref_idx_l1_active(&self) -> u8 {
        if self.slice_type == SliceType::B {
            self.num_ref_idx_l1_active_minus1 + 1
        } else {
            0
        }
    }

    /// RefPicList0 and RefPicList1 of a P or B slice (8.3.4), as the RPS entries they hold;
    /// RefPicList1 is empty for a P slice, both are empty for an I slice. The pictures are
    /// those of the base layer: inter-layer reference pictures (F.8.3.4) are not included.
    ///
    /// Without any picture in NumPicTotalCurr (not allowed in a P or B slice, 7.4.7.2) the lists
    /// are empty.
    pub fn ref_pic_lists(
        &self,
        sps: &Sps,
        pps: &Pps,
    ) -> (Vec<RefPicListEntry>, Vec<RefPicListEntry>) {
        if !self.is_inter() {
            return (vec![], vec![]);
        }
        let rps = match (&self.st_ref_pic_set, self.short_term_ref_pic_set_sps_flag) {
            (Some(set), _) => Some(set),
            (None, true) => sps
                .st_ref_pic_sets
                .get(usize::from(self.short_term_ref_pic_set_idx)),
            (None, false) => None,
        };
        let used =
            |flags: Option<&Vec<bool>>| flags.map_or(0, |f| f.iter().filter(|&&u| u).count());
        let before = used(rps.map(|r| &r.used_by_curr_pic_s0));
        let after = used(rps.map(|r| &r.used_by_curr_pic_s1));
        let lt = used(Some(&self.used_by_curr_pic_lt));
        let curr = pps
            .scc
            .as_ref()
            .is_some_and(|e| e.pps_curr_pic_ref_enabled_flag);
        let modification = self.ref_pic_list_modification.as_ref();

        let entries =
            |kind: fn(u8) -> RefPicListEntry, n: usize| (0..n).map(move |i| kind(i as u8));
        let lt_entries = || entries(RefPicListEntry::LtCurr, lt);
        let list0 = build_ref_pic_list(
            entries(RefPicListEntry::StCurrBefore, before)
                .chain(entries(RefPicListEntry::StCurrAfter, after))
                .chain(lt_entries())
                .collect(),
            curr,
            self.num_pic_total_curr,
            self.num_ref_idx_l0_active_minus1,
            modification
                .filter(|m| m.ref_pic_list_modification_flag_l0)
                .map(|m| m.list_entry_l0.as_slice()),
            true,
        );
        let list1 = if self.slice_type == SliceType::B {
            build_ref_pic_list(
                entries(RefPicListEntry::StCurrAfter, after)
                    .chain(entries(RefPicListEntry::StCurrBefore, before))
                    .chain(lt_entries())
                    .collect(),
                curr,
                self.num_pic_total_curr,
                self.num_ref_idx_l1_active_minus1,
                modification
                    .filter(|m| m.ref_pic_list_modification_flag_l1)
                    .map(|m| m.list_entry_l1.as_slice()),
                false,
            )
        } else {
            vec![]
        };
        (list0, list1)
    }
}

/// One reference picture list from the RPS pictures in candidate order (8-8 / 8-10): the
/// pictures, then the current picture when `curr` (pps_curr_pic_ref_enabled_flag), repeated up
/// to NumRpsCurrTempListX = Max(num_ref_idx_lX_active_minus1 + 1, NumPicTotalCurr); then picked
/// by list_entry_lX or in order. For list 0 (8-9) the last entry is the current picture when
/// `curr`, the list is not modified and NumRpsCurrTempList0 > num_ref_idx_l0_active_minus1 + 1.
fn build_ref_pic_list(
    rps_pictures: Vec<RefPicListEntry>,
    curr: bool,
    num_pic_total_curr: u32,
    num_active_minus1: u8,
    list_entries: Option<&[u8]>,
    list0: bool,
) -> Vec<RefPicListEntry> {
    let num_active = usize::from(num_active_minus1) + 1;
    let num_temp = num_active.max(num_pic_total_curr as usize);
    if rps_pictures.is_empty() && !curr {
        return vec![];
    }
    let mut temp = Vec::with_capacity(num_temp + 1);
    while temp.len() < num_temp {
        for &e in &rps_pictures {
            if temp.len() < num_temp {
                temp.push(e);
            }
        }
        if curr {
            temp.push(RefPicListEntry::CurrPic);
        }
    }
    let mut list: Vec<RefPicListEntry> = match list_entries {
        // list_entry_lX < NumPicTotalCurr <= the length of the temporary list (checked when the
        // header is read; a header built by hand may break it, those entries are left out)
        Some(idx) => idx
            .iter()
            .filter_map(|&i| temp.get(usize::from(i)).copied())
            .collect(),
        None => temp[..num_active].to_vec(),
    };
    if list0 && curr && list_entries.is_none() && num_temp > num_active {
        list[num_active - 1] = RefPicListEntry::CurrPic;
    }
    list
}

/// Ceil(Log2(n)) for n >= 1 (0 for n <= 1): the width of the u(v) elements indexed by a count.
pub(crate) fn ceil_log2(n: u32) -> u8 {
    (32 - n.saturating_sub(1).leading_zeros()) as u8
}

/// Parse a slice segment header from RBSP data, without the slice segment before it.
///
/// A dependent slice segment (dependent_slice_segment_flag 1) takes most of its fields from the
/// independent slice segment before it, so it is an error here; use
/// [`parse_slice_segment_header`] with that header.
pub fn parse_slice_header(
    data: &[u8],
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_type: NalUnitType,
) -> Result<SliceHeader> {
    parse_slice_segment_header(data, sps_map, pps_map, nal_type, None)
}

/// Parse a slice segment header from RBSP data (7.3.6.1).
///
/// `prev_independent` is the header of the last independent slice segment of the same picture:
/// a dependent slice segment copies the fields from slice_type to
/// slice_loop_filter_across_slices_enabled_flag from it (7.4.7.1). Without it a dependent slice
/// segment is an error.
#[allow(clippy::field_reassign_with_default)]
pub fn parse_slice_segment_header(
    data: &[u8],
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_type: NalUnitType,
    prev_independent: Option<&SliceHeader>,
) -> Result<SliceHeader> {
    let mut reader = BitReader::new(data);
    parse_header_fields(&mut reader, sps_map, pps_map, nal_type, prev_independent)
}

/// Parse a slice segment header (7.3.6.1) and its byte_alignment() (7.3.2.12), and return it
/// with the byte offset of slice_segment_data() in `data` (RBSP, NAL unit header removed): the
/// point where CABAC parsing starts (9.3.2.5).
///
/// byte_alignment() must be alignment_bit_equal_to_one followed by zero bits; anything else
/// means the header was not read as it was written.
pub fn parse_slice_segment_header_with_data_offset(
    data: &[u8],
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_type: NalUnitType,
    prev_independent: Option<&SliceHeader>,
) -> Result<(SliceHeader, usize)> {
    let mut reader = BitReader::new(data);
    let header = parse_header_fields(&mut reader, sps_map, pps_map, nal_type, prev_independent)?;
    if !reader.read_bit()? {
        return Err(HevcError::InvalidData(format!(
            "alignment_bit_equal_to_one is 0 at bit {}",
            reader.position() - 1
        )));
    }
    while !reader.is_byte_aligned() {
        if reader.read_bit()? {
            return Err(HevcError::InvalidData(format!(
                "alignment_bit_equal_to_zero is 1 at bit {}",
                reader.position() - 1
            )));
        }
    }
    Ok((header, (reader.position() / 8) as usize))
}

#[allow(clippy::field_reassign_with_default)]
fn parse_header_fields(
    reader: &mut BitReader,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    nal_type: NalUnitType,
    prev_independent: Option<&SliceHeader>,
) -> Result<SliceHeader> {
    let mut header = SliceHeader::default();

    // first_slice_segment_in_pic_flag (1 bit)
    header.first_slice_segment_in_pic_flag = reader.read_bit()?;

    // no_output_of_prior_pics_flag: nal_unit_type BLA_W_LP..=RSV_IRAP_VCL23
    if nal_type.is_irap()
        || matches!(
            nal_type,
            NalUnitType::RsvIrapVcl22 | NalUnitType::RsvIrapVcl23
        )
    {
        header.no_output_of_prior_pics_flag = reader.read_bit()?;
    }

    // slice_pic_parameter_set_id: 0..=63
    header.slice_pic_parameter_set_id =
        reader.read_ue_at_most("slice_pic_parameter_set_id", 63)? as u8;

    // Get PPS and SPS
    let pps = pps_map
        .get(&header.slice_pic_parameter_set_id)
        .ok_or_else(|| {
            HevcError::InvalidData(format!(
                "PPS {} not found",
                header.slice_pic_parameter_set_id
            ))
        })?;

    let sps = sps_map.get(&pps.pps_seq_parameter_set_id).ok_or_else(|| {
        HevcError::InvalidData(format!("SPS {} not found", pps.pps_seq_parameter_set_id))
    })?;

    // dependent_slice_segment_flag
    if !header.first_slice_segment_in_pic_flag {
        if pps.dependent_slice_segments_enabled_flag {
            header.dependent_slice_segment_flag = reader.read_bit()?;
        }

        // slice_segment_address: u(v), Ceil(Log2(PicSizeInCtbsY)) bits, 0..PicSizeInCtbsY - 1
        let pic_size_in_ctbs = sps.pic_width_in_ctbs() * sps.pic_height_in_ctbs();
        header.slice_segment_address = reader.read_bits(ceil_log2(pic_size_in_ctbs))?;
        if header.slice_segment_address >= pic_size_in_ctbs {
            return Err(HevcError::InvalidData(format!(
                "slice_segment_address {} outside the picture's {} CTBs",
                header.slice_segment_address, pic_size_in_ctbs
            )));
        }
    }

    if header.dependent_slice_segment_flag {
        let prev = prev_independent.ok_or_else(|| {
            HevcError::InvalidData(
                "dependent slice segment without the independent slice segment before it"
                    .to_string(),
            )
        })?;
        header = SliceHeader {
            first_slice_segment_in_pic_flag: header.first_slice_segment_in_pic_flag,
            no_output_of_prior_pics_flag: header.no_output_of_prior_pics_flag,
            slice_pic_parameter_set_id: header.slice_pic_parameter_set_id,
            dependent_slice_segment_flag: true,
            slice_segment_address: header.slice_segment_address,
            num_entry_point_offsets: 0,
            offset_len_minus1: 0,
            entry_point_offset_minus1: Vec::new(),
            slice_segment_header_extension_length: 0,
            slice_segment_header_extension_data_byte: Vec::new(),
            ..prev.clone()
        };
    } else {
        parse_independent_slice_fields(reader, &mut header, sps, pps, nal_type)?;
    }

    // Entry points for tiles or WPP
    if pps.tiles_enabled_flag || pps.entropy_coding_sync_enabled_flag {
        parse_entry_point_offsets(reader, &mut header)?;
    }

    if pps.slice_segment_header_extension_present_flag {
        parse_slice_segment_header_extension(reader, &mut header)?;
    }

    Ok(header)
}

/// The slice segment header fields of an independent slice segment (7.3.6.1, the
/// `if( !dependent_slice_segment_flag )` block): slice_type through
/// slice_loop_filter_across_slices_enabled_flag.
fn parse_independent_slice_fields(
    reader: &mut BitReader,
    header: &mut SliceHeader,
    sps: &Sps,
    pps: &Pps,
    nal_type: NalUnitType,
) -> Result<()> {
    for _ in 0..pps.num_extra_slice_header_bits {
        header.slice_reserved_flag.push(reader.read_bit()?);
    }

    // slice_type (ue(v))
    let slice_type_raw = reader.read_ue()?;
    header.slice_type = SliceType::from_u32(slice_type_raw)
        .ok_or_else(|| HevcError::InvalidData(format!("Invalid slice type: {}", slice_type_raw)))?;

    // pic_output_flag
    if pps.output_flag_present_flag {
        header.pic_output_flag = reader.read_bit()?;
    }

    // colour_plane_id
    if sps.separate_colour_plane_flag {
        header.colour_plane_id = reader.read_bits(2)? as u8;
    }

    if !nal_type.is_idr() {
        parse_ref_pic_set_fields(reader, header, sps)?;
    }
    // NumPicTotalCurr (7-55) counts the current picture when it can be a reference
    if pps
        .scc
        .as_ref()
        .is_some_and(|e| e.pps_curr_pic_ref_enabled_flag)
    {
        header.num_pic_total_curr += 1;
    }

    // SAO flags
    if sps.sample_adaptive_offset_enabled_flag {
        header.slice_sao_luma_flag = reader.read_bit()?;
        if chroma_array_type(sps) != 0 {
            header.slice_sao_chroma_flag = reader.read_bit()?;
        }
    }

    if header.slice_type.is_inter() {
        parse_inter_fields(reader, header, sps, pps)?;
    }

    parse_qp_and_filter_fields(reader, header, sps, pps)?;
    Ok(())
}

/// num_entry_point_offsets, offset_len_minus1 and entry_point_offset_minus1[] (7.3.6.1), read
/// when tiles_enabled_flag or entropy_coding_sync_enabled_flag is set.
fn parse_entry_point_offsets(reader: &mut BitReader, header: &mut SliceHeader) -> Result<()> {
    // SECURITY: Limit entry point offsets to prevent DoS via memory exhaustion
    const MAX_ENTRY_POINT_OFFSETS: u32 = 1000; // Reasonable limit
    header.num_entry_point_offsets = reader.read_ue()?;

    if header.num_entry_point_offsets > MAX_ENTRY_POINT_OFFSETS {
        return Err(HevcError::InvalidData(format!(
            "Entry point offsets {} exceeds maximum {}",
            header.num_entry_point_offsets, MAX_ENTRY_POINT_OFFSETS
        )));
    }

    if header.num_entry_point_offsets > 0 {
        // offset_len_minus1: 0..=31 (7.4.7.1). Checked on the u32 before the `+ 1`, which
        // used to be cut to u8 (255 became 0) and could overflow.
        let offset_len_minus1 = reader.read_ue()?;
        if offset_len_minus1 > 31 {
            return Err(HevcError::InvalidData(format!(
                "offset_len_minus1 {} exceeds maximum 31",
                offset_len_minus1
            )));
        }
        header.offset_len_minus1 = offset_len_minus1 as u8;
        let offset_bits = offset_len_minus1 as u8 + 1;

        for _ in 0..header.num_entry_point_offsets {
            header
                .entry_point_offset_minus1
                .push(reader.read_bits(offset_bits)?);
        }
    }
    Ok(())
}

/// slice_segment_header_extension_length and its data bytes (7.3.6.1), read when
/// slice_segment_header_extension_present_flag is set.
fn parse_slice_segment_header_extension(
    reader: &mut BitReader,
    header: &mut SliceHeader,
) -> Result<()> {
    // slice_segment_header_extension_length: 0..=256, then that many data bytes
    let length = reader.read_ue()?;
    if length > 256 {
        return Err(HevcError::InvalidData(format!(
            "slice_segment_header_extension_length {} exceeds maximum 256",
            length
        )));
    }
    header.slice_segment_header_extension_data_byte = (0..length)
        .map(|_| Ok(reader.read_bits(8)? as u8))
        .collect::<Result<_>>()?;
    header.slice_segment_header_extension_length = length;
    Ok(())
}

/// ChromaArrayType: 0 for monochrome or separate colour planes, else chroma_format_idc.
fn chroma_array_type(sps: &Sps) -> u8 {
    if sps.separate_colour_plane_flag {
        0
    } else {
        sps.chroma_format_idc as u8
    }
}

/// slice_pic_order_cnt_lsb through slice_temporal_mvp_enabled_flag (non-IDR pictures):
/// the short-term RPS (coded or picked from the SPS), the long-term pictures, and NumPicTotalCurr.
fn parse_ref_pic_set_fields(
    reader: &mut BitReader,
    header: &mut SliceHeader,
    sps: &Sps,
) -> Result<()> {
    header.slice_pic_order_cnt_lsb = reader.read_bits(sps.log2_max_pic_order_cnt_lsb_minus4 + 4)?;

    let num_sets = sps.st_ref_pic_sets.len();
    header.short_term_ref_pic_set_sps_flag = reader.read_bit()?;
    let curr_rps = if !header.short_term_ref_pic_set_sps_flag {
        let set = parse_st_ref_pic_set(
            reader,
            num_sets,
            num_sets,
            &sps.st_ref_pic_sets,
            sps.max_dec_pic_buffering_minus1(),
        )?;
        header.st_ref_pic_set = Some(set);
        header.st_ref_pic_set.as_ref()
    } else {
        if num_sets == 0 {
            return Err(HevcError::InvalidData(
                "short_term_ref_pic_set_sps_flag 1 but the SPS has no short-term RPS".to_string(),
            ));
        }
        // short_term_ref_pic_set_idx: u(v), Ceil(Log2(num_short_term_ref_pic_sets)) bits
        let idx = reader.read_bits(ceil_log2(num_sets as u32))?;
        if idx as usize >= num_sets {
            return Err(HevcError::InvalidData(format!(
                "short_term_ref_pic_set_idx {} not below num_short_term_ref_pic_sets {}",
                idx, num_sets
            )));
        }
        header.short_term_ref_pic_set_idx = idx as u8;
        sps.st_ref_pic_sets.get(idx as usize)
    };
    let (st_size, st_used) = curr_rps.map_or((0, 0), |rps| {
        (rps.num_delta_pocs() as i64, rps.num_used_by_curr() as u32)
    });
    header.num_pic_total_curr = st_used;

    if sps.long_term_ref_pics_present_flag {
        parse_long_term_pictures(reader, header, sps, st_size)?;
    }

    if sps.sps_temporal_mvp_enabled_flag {
        header.slice_temporal_mvp_enabled_flag = reader.read_bit()?;
    }
    Ok(())
}

/// num_long_term_sps, num_long_term_pics and the long-term entries (PocLsbLt, UsedByCurrPicLt).
fn parse_long_term_pictures(
    reader: &mut BitReader,
    header: &mut SliceHeader,
    sps: &Sps,
    st_size: i64,
) -> Result<()> {
    let num_lt_sps_max = sps.lt_ref_pic_poc_lsb_sps.len() as u32;
    let num_long_term_sps = if num_lt_sps_max > 0 {
        reader.read_ue_at_most("num_long_term_sps", num_lt_sps_max)?
    } else {
        0
    };
    // num_long_term_pics: 0..=sps_max_dec_pic_buffering_minus1 - NumNegativePics -
    // NumPositivePics - num_long_term_sps (7.4.7.1)
    let room =
        (i64::from(sps.max_dec_pic_buffering_minus1()) - st_size - i64::from(num_long_term_sps))
            .max(0) as u32;
    let num_long_term_pics = reader.read_ue_at_most("num_long_term_pics", room)?;
    header.num_long_term_sps = num_long_term_sps as u8;
    header.num_long_term_pics = num_long_term_pics as u8;

    let lt_idx_bits = ceil_log2(num_lt_sps_max);
    for i in 0..num_long_term_sps + num_long_term_pics {
        if i < num_long_term_sps {
            // lt_idx_sps: coded when num_long_term_ref_pics_sps > 1, which is when
            // Ceil(Log2(num_long_term_ref_pics_sps)) > 0
            let idx = reader.read_bits(lt_idx_bits)?;
            if idx >= num_lt_sps_max {
                return Err(HevcError::InvalidData(format!(
                    "lt_idx_sps {} not below num_long_term_ref_pics_sps {}",
                    idx, num_lt_sps_max
                )));
            }
            header.lt_idx_sps.push(idx as u8);
            header
                .poc_lsb_lt
                .push(sps.lt_ref_pic_poc_lsb_sps[idx as usize]);
            header
                .used_by_curr_pic_lt
                .push(sps.used_by_curr_pic_lt_sps_flag[idx as usize]);
        } else {
            header
                .poc_lsb_lt
                .push(reader.read_bits(sps.log2_max_pic_order_cnt_lsb_minus4 + 4)?);
            header.used_by_curr_pic_lt.push(reader.read_bit()?);
        }
        let msb_present = reader.read_bit()?;
        header.delta_poc_msb_present_flag.push(msb_present);
        header
            .delta_poc_msb_cycle_lt
            .push(if msb_present { reader.read_ue()? } else { 0 });
    }
    header.num_pic_total_curr += header.used_by_curr_pic_lt.iter().filter(|&&u| u).count() as u32;
    Ok(())
}

/// P and B slices: num_ref_idx_active_override_flag through five_minus_max_num_merge_cand.
fn parse_inter_fields(
    reader: &mut BitReader,
    header: &mut SliceHeader,
    sps: &Sps,
    pps: &Pps,
) -> Result<()> {
    let is_b = header.slice_type == SliceType::B;
    header.num_ref_idx_active_override_flag = reader.read_bit()?;
    if header.num_ref_idx_active_override_flag {
        // num_ref_idx_active_override_flag: num_ref_idx_lX_active_minus1 0..=14
        header.num_ref_idx_l0_active_minus1 =
            reader.read_ue_at_most("num_ref_idx_l0_active_minus1", 14)? as u8;
        if is_b {
            header.num_ref_idx_l1_active_minus1 =
                reader.read_ue_at_most("num_ref_idx_l1_active_minus1", 14)? as u8;
        }
    } else {
        header.num_ref_idx_l0_active_minus1 = pps.num_ref_idx_l0_default_active_minus1;
        header.num_ref_idx_l1_active_minus1 = pps.num_ref_idx_l1_default_active_minus1;
    }

    if pps.lists_modification_present_flag && header.num_pic_total_curr > 1 {
        header.ref_pic_list_modification = Some(parse_ref_pic_lists_modification(reader, header)?);
    }

    if is_b {
        header.mvd_l1_zero_flag = reader.read_bit()?;
    }
    if pps.cabac_init_present_flag {
        header.cabac_init_flag = reader.read_bit()?;
    }

    if header.slice_temporal_mvp_enabled_flag {
        if is_b {
            header.collocated_from_l0_flag = reader.read_bit()?;
        }
        let num_ref_minus1 = if header.collocated_from_l0_flag {
            header.num_ref_idx_l0_active_minus1
        } else {
            header.num_ref_idx_l1_active_minus1
        };
        if num_ref_minus1 > 0 {
            header.collocated_ref_idx =
                reader.read_ue_at_most("collocated_ref_idx", u32::from(num_ref_minus1))? as u8;
        }
    }

    if (pps.weighted_pred_flag && header.slice_type == SliceType::P)
        || (pps.weighted_bipred_flag && is_b)
    {
        header.pred_weight_table = Some(parse_pred_weight_table(reader, header, sps, pps)?);
    }

    // five_minus_max_num_merge_cand: MaxNumMergeCand 1..=5
    header.five_minus_max_num_merge_cand =
        reader.read_ue_at_most("five_minus_max_num_merge_cand", 4)? as u8;

    // use_integer_mv_flag: coded when motion_vector_resolution_control_idc is 2, else equal to
    // it (7.4.7.1)
    let mv_resolution = sps
        .sps_extension
        .scc
        .as_ref()
        .map_or(0, |scc| scc.motion_vector_resolution_control_idc);
    header.use_integer_mv_flag = if mv_resolution == 2 {
        reader.read_bit()?
    } else {
        mv_resolution != 0
    };
    Ok(())
}

/// ref_pic_lists_modification() (7.3.6.2): list_entry_lX in Ceil(Log2(NumPicTotalCurr)) bits.
fn parse_ref_pic_lists_modification(
    reader: &mut BitReader,
    header: &SliceHeader,
) -> Result<RefPicListModification> {
    let total = header.num_pic_total_curr;
    let bits = ceil_log2(total);
    let read_list = |reader: &mut BitReader, n: u8| -> Result<Vec<u8>> {
        (0..=n)
            .map(|_| {
                let entry = reader.read_bits(bits)?;
                if entry >= total {
                    return Err(HevcError::InvalidData(format!(
                        "list_entry {} not below NumPicTotalCurr {}",
                        entry, total
                    )));
                }
                Ok(entry as u8)
            })
            .collect()
    };
    let mut m = RefPicListModification {
        ref_pic_list_modification_flag_l0: reader.read_bit()?,
        ..RefPicListModification::default()
    };
    if m.ref_pic_list_modification_flag_l0 {
        m.list_entry_l0 = read_list(reader, header.num_ref_idx_l0_active_minus1)?;
    }
    if header.slice_type == SliceType::B {
        m.ref_pic_list_modification_flag_l1 = reader.read_bit()?;
        if m.ref_pic_list_modification_flag_l1 {
            m.list_entry_l1 = read_list(reader, header.num_ref_idx_l1_active_minus1)?;
        }
    }
    Ok(m)
}

/// pred_weight_table() (7.3.6.3). Weights are LumaWeightLX / ChromaWeightLX (7.4.7.3); offsets
/// are the coded luma_offset_lX and delta_chroma_offset_lX.
///
/// luma_weight_lX_flag[i] and chroma_weight_lX_flag[i] are coded only when RefPicListX[i] is
/// not the current picture (PicOrderCnt or layer differs); with pps_curr_pic_ref_enabled_flag
/// an entry can be the current picture, its flags are then inferred to be 0 (default weights).
fn parse_pred_weight_table(
    reader: &mut BitReader,
    header: &SliceHeader,
    sps: &Sps,
    pps: &Pps,
) -> Result<PredWeightTable> {
    let chroma = chroma_array_type(sps) != 0;
    let (half_y, half_c) = wp_offset_half_ranges(sps);
    let mut t = PredWeightTable::default();
    let luma_denom = reader.read_ue_at_most("luma_log2_weight_denom", 7)?;
    t.luma_log2_weight_denom = luma_denom as u8;
    let mut chroma_denom = 0;
    if chroma {
        // ChromaLog2WeightDenom = luma_log2_weight_denom + delta: 0..=7
        let delta = reader.read_se_in(
            "delta_chroma_log2_weight_denom",
            -(luma_denom as i32),
            7 - luma_denom as i32,
        )?;
        t.delta_chroma_log2_weight_denom = delta as i8;
        chroma_denom = (luma_denom as i32 + delta) as u32;
    }

    let mut lists = vec![header.num_ref_idx_l0_active_minus1];
    if header.slice_type == SliceType::B {
        lists.push(header.num_ref_idx_l1_active_minus1);
    }
    let (ref_list0, ref_list1) = header.ref_pic_lists(sps, pps);
    for (list, &n_minus1) in lists.iter().enumerate() {
        let n = usize::from(n_minus1) + 1;
        let refs = if list == 0 { &ref_list0 } else { &ref_list1 };
        let coded: Vec<bool> = (0..n)
            .map(|i| refs.get(i) != Some(&RefPicListEntry::CurrPic))
            .collect();
        let read_flags = |reader: &mut BitReader| -> Result<Vec<bool>> {
            coded
                .iter()
                .map(|&c| if c { reader.read_bit() } else { Ok(false) })
                .collect()
        };
        let luma_flags = read_flags(reader)?;
        let chroma_flags = if chroma {
            read_flags(reader)?
        } else {
            vec![false; n]
        };
        if list == 0 {
            t.luma_weight_l0_flag = luma_flags.clone();
            t.chroma_weight_l0_flag = chroma_flags.clone();
        } else {
            t.luma_weight_l1_flag = luma_flags.clone();
            t.chroma_weight_l1_flag = chroma_flags.clone();
        }
        let (lw, lo, cw, co) = parse_pred_weights(
            reader,
            &luma_flags,
            &chroma_flags,
            (luma_denom, chroma_denom),
            (half_y, half_c),
        )?;
        if list == 0 {
            (
                t.luma_weight_l0,
                t.luma_offset_l0,
                t.chroma_weight_l0,
                t.chroma_offset_l0,
            ) = (lw, lo, cw, co);
        } else {
            (
                t.luma_weight_l1,
                t.luma_offset_l1,
                t.chroma_weight_l1,
                t.chroma_offset_l1,
            ) = (lw, lo, cw, co);
        }
    }
    Ok(t)
}

/// WpOffsetHalfRangeY and WpOffsetHalfRangeC (7-56, 7-57): 1 << 7, or 1 << (BitDepth - 1) with
/// high_precision_offsets_enabled_flag.
fn wp_offset_half_ranges(sps: &Sps) -> (i32, i32) {
    let high_precision = sps
        .sps_extension
        .range
        .as_ref()
        .is_some_and(|r| r.high_precision_offsets_enabled_flag);
    let half_range = |bit_depth_minus8: u8| -> i32 {
        if high_precision {
            1 << (bit_depth_minus8 + 7)
        } else {
            1 << 7
        }
    };
    (
        half_range(sps.bit_depth_luma_minus8),
        half_range(sps.bit_depth_chroma_minus8),
    )
}

/// LumaWeightLX, luma_offset_lX, ChromaWeightLX and delta_chroma_offset_lX of one list.
type ListWeights = (Vec<i16>, Vec<i16>, Vec<[i16; 2]>, Vec<[i32; 2]>);

/// The per-entry part of pred_weight_table() for one reference list (7.3.6.3, the loop after
/// the luma / chroma weight flags): delta_luma_weight_lX, luma_offset_lX, delta_chroma_weight_lX
/// and delta_chroma_offset_lX for every entry whose flag is set, default weights otherwise.
/// `denoms` is (luma_log2_weight_denom, ChromaLog2WeightDenom), `half_ranges`
/// (WpOffsetHalfRangeY, WpOffsetHalfRangeC).
fn parse_pred_weights(
    reader: &mut BitReader,
    luma_flags: &[bool],
    chroma_flags: &[bool],
    (luma_denom, chroma_denom): (u32, u32),
    (half_y, half_c): (i32, i32),
) -> Result<ListWeights> {
    let n = luma_flags.len();
    let (mut lw, mut lo, mut cw, mut co) = (vec![], vec![], vec![], vec![]);
    for i in 0..n {
        let (mut weight, mut offset) = (1i16 << luma_denom, 0i16);
        if luma_flags[i] {
            weight += reader.read_se_in("delta_luma_weight", -128, 127)? as i16;
            offset = reader.read_se_in("luma_offset", -half_y, half_y - 1)? as i16;
        }
        lw.push(weight);
        lo.push(offset);
        let mut weights = [1i16 << chroma_denom; 2];
        let mut offsets = [0i32; 2];
        if chroma_flags[i] {
            for j in 0..2 {
                weights[j] += reader.read_se_in("delta_chroma_weight", -128, 127)? as i16;
                offsets[j] =
                    reader.read_se_in("delta_chroma_offset", -4 * half_c, 4 * half_c - 1)?;
            }
        }
        cw.push(weights);
        co.push(offsets);
    }
    Ok((lw, lo, cw, co))
}

/// slice_qp_delta through slice_loop_filter_across_slices_enabled_flag.
fn parse_qp_and_filter_fields(
    reader: &mut BitReader,
    header: &mut SliceHeader,
    sps: &Sps,
    pps: &Pps,
) -> Result<()> {
    // SliceQpY = 26 + init_qp_minus26 + slice_qp_delta: -QpBdOffsetY..=51 (7.4.7.1)
    let qp_bd_offset = 6 * i32::from(sps.bit_depth_luma_minus8);
    let base = 26 + i32::from(pps.init_qp_minus26);
    header.slice_qp_delta =
        reader.read_se_in("slice_qp_delta", -qp_bd_offset - base, 51 - base)? as i8;

    if pps.pps_slice_chroma_qp_offsets_present_flag {
        header.slice_cb_qp_offset = reader.read_se_in("slice_cb_qp_offset", -12, 12)? as i8;
        header.slice_cr_qp_offset = reader.read_se_in("slice_cr_qp_offset", -12, 12)? as i8;
    }
    if let Some(scc) = pps
        .scc
        .as_ref()
        .filter(|e| e.pps_slice_act_qp_offsets_present_flag)
    {
        // PpsActQpOffsetX + slice_act_x_qp_offset: -12..=12 (7.4.7.1)
        let mut act = |name: &str, pps_offset: i32| -> Result<i8> {
            Ok(reader.read_se_in(name, -12 - pps_offset, 12 - pps_offset)? as i8)
        };
        header.slice_act_y_qp_offset =
            act("slice_act_y_qp_offset", scc.pps_act_y_qp_offset_plus5 - 5)?;
        header.slice_act_cb_qp_offset =
            act("slice_act_cb_qp_offset", scc.pps_act_cb_qp_offset_plus5 - 5)?;
        header.slice_act_cr_qp_offset =
            act("slice_act_cr_qp_offset", scc.pps_act_cr_qp_offset_plus3 - 3)?;
    }
    if pps.chroma_qp_offset_list_enabled_flag {
        header.cu_chroma_qp_offset_enabled_flag = reader.read_bit()?;
    }

    if pps.deblocking_filter_override_enabled_flag {
        header.deblocking_filter_override_flag = reader.read_bit()?;
    }
    // Absent offsets are inferred from the PPS, also when an override disables the filter
    // (7.4.7.1).
    header.slice_beta_offset_div2 = pps.pps_beta_offset_div2;
    header.slice_tc_offset_div2 = pps.pps_tc_offset_div2;
    if header.deblocking_filter_override_flag {
        header.slice_deblocking_filter_disabled_flag = reader.read_bit()?;
        if !header.slice_deblocking_filter_disabled_flag {
            header.slice_beta_offset_div2 =
                reader.read_se_in("slice_beta_offset_div2", -6, 6)? as i8;
            header.slice_tc_offset_div2 = reader.read_se_in("slice_tc_offset_div2", -6, 6)? as i8;
        }
    } else {
        header.slice_deblocking_filter_disabled_flag = pps.pps_deblocking_filter_disabled_flag;
    }

    // Inferred equal to pps_loop_filter_across_slices_enabled_flag when absent (7.4.7.1).
    header.slice_loop_filter_across_slices_enabled_flag =
        pps.pps_loop_filter_across_slices_enabled_flag;
    if pps.pps_loop_filter_across_slices_enabled_flag
        && (header.slice_sao_luma_flag
            || header.slice_sao_chroma_flag
            || !header.slice_deblocking_filter_disabled_flag)
    {
        header.slice_loop_filter_across_slices_enabled_flag = reader.read_bit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slice_type() {
        assert!(SliceType::I.is_intra());
        assert!(!SliceType::I.is_inter());

        assert!(SliceType::P.is_inter());
        assert!(SliceType::B.is_inter());

        assert_eq!(SliceType::I.name(), "I");
        assert_eq!(SliceType::P.name(), "P");
        assert_eq!(SliceType::B.name(), "B");
    }

    #[test]
    fn test_slice_header_defaults() {
        let header = SliceHeader::default();
        assert!(header.first_slice_segment_in_pic_flag);
        assert!(header.is_intra());
        assert_eq!(header.max_num_merge_cand(), 5);
    }
}
