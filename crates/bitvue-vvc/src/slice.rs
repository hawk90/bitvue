//! VVC picture header (H.266 7.3.2.7/7.3.2.8, semantics 7.4.3.8) and slice header (7.3.7.1,
//! semantics 7.4.8), up to the `byte_alignment()` where `slice_data()` starts.
//!
//! Both need the active parameter sets: the picture header names its PPS
//! (`ph_pic_parameter_set_id`), the PPS its SPS, and the slice header follows its picture
//! header, which is either the last PH NAL unit or embedded in the slice header itself.

use std::collections::HashMap;

use crate::bitreader::{check_range, BitReader};
use crate::error::{Result, VvcError};
use crate::nal::NalUnitType;
use crate::pps::{rect_ctb_addrs, CtbRect, Pps, SliceLayout, TileLayout};
use crate::sps::{
    ceil_log2, parse_ref_pic_list_struct, ChromaFormat, RefPicListStruct, RplContext, Sps,
};
use serde::{Deserialize, Serialize};

fn invalid(msg: String) -> VvcError {
    VvcError::InvalidData(msg)
}

/// SPSs, PPSs and ALF APSs by id, as received so far.
#[derive(Debug, Clone, Default)]
pub struct ParameterSets {
    pub sps: HashMap<u8, Sps>,
    pub pps: HashMap<u8, Pps>,
    /// ALF APSs by `aps_adaptation_parameter_set_id`.
    pub alf_aps: HashMap<u8, crate::aps::AlfAps>,
}

impl ParameterSets {
    /// The PPS `pps_id` and the SPS it refers to, checked against each other (7.4.3.5).
    pub fn active(&self, pps_id: u32) -> Result<(&Sps, &Pps)> {
        let pps = u8::try_from(pps_id)
            .ok()
            .and_then(|id| self.pps.get(&id))
            .ok_or_else(|| invalid(format!("PPS {pps_id} not received")))?;
        let sps = self.sps.get(&pps.pps_seq_parameter_set_id).ok_or_else(|| {
            invalid(format!(
                "SPS {} (of PPS {pps_id}) not received",
                pps.pps_seq_parameter_set_id
            ))
        })?;
        pps.check_with_sps(sps)?;
        Ok((sps, pps))
    }
}

/// `sh_slice_type` (Table 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SliceType {
    B,
    P,
    #[default]
    I,
}

impl SliceType {
    fn from_ue(v: u32) -> Self {
        match v {
            0 => SliceType::B,
            1 => SliceType::P,
            _ => SliceType::I,
        }
    }
}

/// `ref_pic_lists()` (7.3.9): per list, the structure in use and the long-term POC fields
/// signalled with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefPicLists {
    pub rpl_sps_flag: [bool; 2],
    pub rpl_idx: [u32; 2],
    /// The structure: from the SPS (`rpl_sps_flag`) or signalled here.
    pub lists: [RefPicListStruct; 2],
    pub poc_lsb_lt: [Vec<u32>; 2],
    pub delta_poc_msb_cycle_present_flag: [Vec<bool>; 2],
    pub delta_poc_msb_cycle_lt: [Vec<u32>; 2],
}

impl RefPicLists {
    pub fn num_ref_entries(&self, i: usize) -> u32 {
        self.lists[i].num_ref_entries
    }
}

fn parse_ref_pic_lists(r: &mut BitReader, sps: &Sps, pps: &Pps) -> Result<RefPicLists> {
    let mut out = RefPicLists::default();
    let ctx = RplContext::from_sps(sps);
    for i in 0..2 {
        let n = u32::from(sps.sps_num_ref_pic_lists[i]);
        let signalled = i == 0 || pps.pps_rpl1_idx_present_flag;
        out.rpl_sps_flag[i] = if n > 0 && signalled {
            r.read_bit()?
        } else if n == 0 {
            false
        } else {
            // i == 1 without pps_rpl1_idx_present_flag: same as list 0.
            out.rpl_sps_flag[0]
        };
        if out.rpl_sps_flag[i] {
            out.rpl_idx[i] = if n > 1 && signalled {
                r.read_u_in("rpl_idx", ceil_log2(n) as u8, 0, n - 1)?
            } else if n == 1 {
                0
            } else {
                out.rpl_idx[0]
            };
            let structs = &sps.ref_pic_list_structs[i];
            out.lists[i] = structs
                .get(out.rpl_idx[i] as usize)
                .cloned()
                .ok_or_else(|| {
                    invalid(format!("rpl_idx[{i}] {} has no SPS list", out.rpl_idx[i]))
                })?;
        } else {
            out.lists[i] = parse_ref_pic_list_struct(r, n, n, &ctx)?;
        }
        let log2_lsb = sps.sps_log2_max_pic_order_cnt_lsb_minus4 + 4;
        for _ in 0..out.lists[i].num_ltrp_entries() {
            if out.lists[i].ltrp_in_header_flag {
                out.poc_lsb_lt[i].push(r.read_bits(log2_lsb)?);
            }
            let present = r.read_bit()?;
            out.delta_poc_msb_cycle_present_flag[i].push(present);
            out.delta_poc_msb_cycle_lt[i].push(if present {
                r.read_ue_in(
                    "delta_poc_msb_cycle_lt",
                    0,
                    1u32 << (32 - u32::from(log2_lsb)),
                )?
            } else {
                0
            });
        }
    }
    Ok(out)
}

/// `pred_weight_table()` (7.3.8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredWeightTable {
    pub luma_log2_weight_denom: u32,
    pub delta_chroma_log2_weight_denom: i32,
    pub num_weights: [u32; 2],
    pub luma_weight_flag: [Vec<bool>; 2],
    pub chroma_weight_flag: [Vec<bool>; 2],
    pub delta_luma_weight: [Vec<i32>; 2],
    pub luma_offset: [Vec<i32>; 2],
    pub delta_chroma_weight: [Vec<[i32; 2]>; 2],
    pub delta_chroma_offset: [Vec<[i32; 2]>; 2],
}

fn parse_pred_weight_table(
    r: &mut BitReader,
    sps: &Sps,
    pps: &Pps,
    lists: &RefPicLists,
    num_ref_idx_active: [u32; 2],
) -> Result<PredWeightTable> {
    let chroma = sps.sps_chroma_format_idc != ChromaFormat::Monochrome;
    let mut t = PredWeightTable {
        luma_log2_weight_denom: r.read_ue_in("luma_log2_weight_denom", 0, 7)?,
        ..PredWeightTable::default()
    };
    if chroma {
        let l = t.luma_log2_weight_denom as i32;
        t.delta_chroma_log2_weight_denom =
            r.read_se_in("delta_chroma_log2_weight_denom", -l, 7 - l)?;
    }
    for list in 0..2 {
        let n = if list == 1 && !(pps.pps_weighted_bipred_flag && lists.num_ref_entries(1) > 0) {
            0
        } else if pps.pps_wp_info_in_ph_flag {
            let name = if list == 0 {
                "num_l0_weights"
            } else {
                "num_l1_weights"
            };
            r.read_ue_in(name, 0, lists.num_ref_entries(list).min(15))?
        } else {
            num_ref_idx_active[list]
        };
        t.num_weights[list] = n;
        for _ in 0..n {
            t.luma_weight_flag[list].push(r.read_bit()?);
        }
        for _ in 0..n {
            t.chroma_weight_flag[list].push(chroma && r.read_bit()?);
        }
        for i in 0..n as usize {
            let (w, o) = if t.luma_weight_flag[list][i] {
                (
                    r.read_se_in("delta_luma_weight", -128, 127)?,
                    r.read_se_in("luma_offset", -128, 127)?,
                )
            } else {
                (0, 0)
            };
            t.delta_luma_weight[list].push(w);
            t.luma_offset[list].push(o);
            let mut cw = [0; 2];
            let mut co = [0; 2];
            if t.chroma_weight_flag[list][i] {
                for j in 0..2 {
                    cw[j] = r.read_se_in("delta_chroma_weight", -128, 127)?;
                    co[j] = r.read_se_in("delta_chroma_offset", -4 * 128, 4 * 127)?;
                }
            }
            t.delta_chroma_weight[list].push(cw);
            t.delta_chroma_offset[list].push(co);
        }
    }
    Ok(t)
}

/// Deblocking parameters of a picture or slice header.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeblockingParams {
    pub disabled_flag: bool,
    pub luma_beta_offset_div2: i32,
    pub luma_tc_offset_div2: i32,
    pub cb_beta_offset_div2: i32,
    pub cb_tc_offset_div2: i32,
    pub cr_beta_offset_div2: i32,
    pub cr_tc_offset_div2: i32,
}

fn parse_deblocking_offsets(
    r: &mut BitReader,
    pps: &Pps,
    prefix: &str,
    d: &mut DeblockingParams,
) -> Result<()> {
    let mut se = |n: &str| r.read_se_in(&format!("{prefix}_{n}"), -12, 12);
    d.luma_beta_offset_div2 = se("luma_beta_offset_div2")?;
    d.luma_tc_offset_div2 = se("luma_tc_offset_div2")?;
    if pps.pps_chroma_tool_offsets_present_flag {
        d.cb_beta_offset_div2 = se("cb_beta_offset_div2")?;
        d.cb_tc_offset_div2 = se("cb_tc_offset_div2")?;
        d.cr_beta_offset_div2 = se("cr_beta_offset_div2")?;
        d.cr_tc_offset_div2 = se("cr_tc_offset_div2")?;
    } else {
        d.cb_beta_offset_div2 = d.luma_beta_offset_div2;
        d.cb_tc_offset_div2 = d.luma_tc_offset_div2;
        d.cr_beta_offset_div2 = d.luma_beta_offset_div2;
        d.cr_tc_offset_div2 = d.luma_tc_offset_div2;
    }
    Ok(())
}

/// ALF settings of a picture or slice header.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlfParams {
    pub enabled_flag: bool,
    pub aps_id_luma: Vec<u8>,
    pub cb_enabled_flag: bool,
    pub cr_enabled_flag: bool,
    pub aps_id_chroma: u8,
    pub cc_cb_enabled_flag: bool,
    pub cc_cb_aps_id: u8,
    pub cc_cr_enabled_flag: bool,
    pub cc_cr_aps_id: u8,
}

fn parse_alf(r: &mut BitReader, sps: &Sps) -> Result<AlfParams> {
    let mut a = AlfParams {
        enabled_flag: r.read_bit()?,
        ..AlfParams::default()
    };
    if a.enabled_flag {
        let n = r.read_bits(3)?;
        for _ in 0..n {
            a.aps_id_luma.push(r.read_bits(3)? as u8);
        }
        if sps.sps_chroma_format_idc != ChromaFormat::Monochrome {
            a.cb_enabled_flag = r.read_bit()?;
            a.cr_enabled_flag = r.read_bit()?;
        }
        if a.cb_enabled_flag || a.cr_enabled_flag {
            a.aps_id_chroma = r.read_bits(3)? as u8;
        }
        if sps.alf.ccalf_enabled_flag {
            a.cc_cb_enabled_flag = r.read_bit()?;
            if a.cc_cb_enabled_flag {
                a.cc_cb_aps_id = r.read_bits(3)? as u8;
            }
            a.cc_cr_enabled_flag = r.read_bit()?;
            if a.cc_cr_enabled_flag {
                a.cc_cr_aps_id = r.read_bits(3)? as u8;
            }
        }
    }
    Ok(a)
}

/// Partition constraints of a picture header (signalled or inferred from the SPS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhPartition {
    pub log2_diff_min_qt_min_cb_intra_slice_luma: u32,
    pub max_mtt_hierarchy_depth_intra_slice_luma: u32,
    pub log2_diff_max_bt_min_qt_intra_slice_luma: u32,
    pub log2_diff_max_tt_min_qt_intra_slice_luma: u32,
    pub log2_diff_min_qt_min_cb_intra_slice_chroma: u32,
    pub max_mtt_hierarchy_depth_intra_slice_chroma: u32,
    pub log2_diff_max_bt_min_qt_intra_slice_chroma: u32,
    pub log2_diff_max_tt_min_qt_intra_slice_chroma: u32,
    pub log2_diff_min_qt_min_cb_inter_slice: u32,
    pub max_mtt_hierarchy_depth_inter_slice: u32,
    pub log2_diff_max_bt_min_qt_inter_slice: u32,
    pub log2_diff_max_tt_min_qt_inter_slice: u32,
}

/// `picture_header_structure()` (7.3.2.8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureHeader {
    pub ph_gdr_or_irap_pic_flag: bool,
    pub ph_non_ref_pic_flag: bool,
    pub ph_gdr_pic_flag: bool,
    pub ph_inter_slice_allowed_flag: bool,
    pub ph_intra_slice_allowed_flag: bool,
    pub ph_pic_parameter_set_id: u32,
    pub ph_pic_order_cnt_lsb: u32,
    pub ph_recovery_poc_cnt: u32,
    pub ph_extra_bit: Vec<bool>,
    pub ph_poc_msb_cycle_present_flag: bool,
    pub ph_poc_msb_cycle_val: u32,
    pub alf: AlfParams,
    pub ph_lmcs_enabled_flag: bool,
    pub ph_lmcs_aps_id: u8,
    pub ph_chroma_residual_scale_flag: bool,
    pub ph_explicit_scaling_list_enabled_flag: bool,
    pub ph_scaling_list_aps_id: u8,
    pub ph_virtual_boundaries_present_flag: bool,
    pub ph_virtual_boundary_pos_x_minus1: Vec<u32>,
    pub ph_virtual_boundary_pos_y_minus1: Vec<u32>,
    pub ph_pic_output_flag: bool,
    /// `ref_pic_lists()` in the picture header (`pps_rpl_info_in_ph_flag`).
    pub ref_pic_lists: Option<RefPicLists>,
    pub ph_partition_constraints_override_flag: bool,
    pub partition: PhPartition,
    pub ph_cu_qp_delta_subdiv_intra_slice: u32,
    pub ph_cu_chroma_qp_offset_subdiv_intra_slice: u32,
    pub ph_cu_qp_delta_subdiv_inter_slice: u32,
    pub ph_cu_chroma_qp_offset_subdiv_inter_slice: u32,
    pub ph_temporal_mvp_enabled_flag: bool,
    pub ph_collocated_from_l0_flag: bool,
    pub ph_collocated_ref_idx: u32,
    pub ph_mmvd_fullpel_only_flag: bool,
    pub ph_mvd_l1_zero_flag: bool,
    pub ph_bdof_disabled_flag: bool,
    pub ph_dmvr_disabled_flag: bool,
    pub ph_prof_disabled_flag: bool,
    pub pred_weight_table: Option<PredWeightTable>,
    pub ph_qp_delta: i32,
    pub ph_joint_cbcr_sign_flag: bool,
    pub ph_sao_luma_enabled_flag: bool,
    pub ph_sao_chroma_enabled_flag: bool,
    pub ph_deblocking_params_present_flag: bool,
    pub deblocking: DeblockingParams,
    pub ph_extension_data_byte: Vec<u8>,
}

/// `picture_header_structure()` at the reader's position (7.3.2.8, ranges 7.4.3.8).
pub fn parse_picture_header_structure(
    r: &mut BitReader,
    ps: &ParameterSets,
) -> Result<PictureHeader> {
    let mut h = PictureHeader {
        ph_gdr_or_irap_pic_flag: r.read_bit()?,
        ph_non_ref_pic_flag: r.read_bit()?,
        ph_intra_slice_allowed_flag: true,
        ph_pic_output_flag: true,
        ph_collocated_from_l0_flag: true,
        ..PictureHeader::default()
    };
    if h.ph_gdr_or_irap_pic_flag {
        h.ph_gdr_pic_flag = r.read_bit()?;
    }
    h.ph_inter_slice_allowed_flag = r.read_bit()?;
    if h.ph_inter_slice_allowed_flag {
        h.ph_intra_slice_allowed_flag = r.read_bit()?;
    }
    h.ph_pic_parameter_set_id = r.read_ue_in("ph_pic_parameter_set_id", 0, 63)?;
    let (sps, pps) = ps.active(h.ph_pic_parameter_set_id)?;
    if h.ph_gdr_pic_flag && !sps.sps_gdr_enabled_flag {
        return Err(invalid(
            "ph_gdr_pic_flag is 1 without sps_gdr_enabled_flag".to_string(),
        ));
    }
    let log2_lsb = sps.sps_log2_max_pic_order_cnt_lsb_minus4 + 4;
    h.ph_pic_order_cnt_lsb = r.read_bits(log2_lsb)?;
    if h.ph_gdr_pic_flag {
        h.ph_recovery_poc_cnt = r.read_ue_in("ph_recovery_poc_cnt", 0, sps.max_poc_lsb() - 1)?;
    }
    for b in &sps.sps_extra_ph_bit_present_flag {
        if *b {
            h.ph_extra_bit.push(r.read_bit()?);
        }
    }
    if sps.sps_poc_msb_cycle_flag {
        h.ph_poc_msb_cycle_present_flag = r.read_bit()?;
        if h.ph_poc_msb_cycle_present_flag {
            h.ph_poc_msb_cycle_val = r.read_bits(sps.sps_poc_msb_cycle_len_minus1 + 1)?;
        }
    }
    if sps.alf.alf_enabled_flag && pps.pps_alf_info_in_ph_flag {
        h.alf = parse_alf(r, sps)?;
    }
    let chroma = sps.sps_chroma_format_idc != ChromaFormat::Monochrome;
    if sps.lmcs.lmcs_enabled_flag {
        h.ph_lmcs_enabled_flag = r.read_bit()?;
        if h.ph_lmcs_enabled_flag {
            h.ph_lmcs_aps_id = r.read_bits(2)? as u8;
            if chroma {
                h.ph_chroma_residual_scale_flag = r.read_bit()?;
            }
        }
    }
    if sps.sps_explicit_scaling_list_enabled_flag {
        h.ph_explicit_scaling_list_enabled_flag = r.read_bit()?;
        if h.ph_explicit_scaling_list_enabled_flag {
            h.ph_scaling_list_aps_id = r.read_bits(3)? as u8;
        }
    }
    if sps.sps_virtual_boundaries_enabled_flag && !sps.sps_virtual_boundaries_present_flag {
        h.ph_virtual_boundaries_present_flag = r.read_bit()?;
        if h.ph_virtual_boundaries_present_flag {
            h.ph_virtual_boundary_pos_x_minus1 = crate::sps::parse_virtual_boundaries(
                r,
                "ph_ver",
                pps.pps_pic_width_in_luma_samples,
            )?;
            h.ph_virtual_boundary_pos_y_minus1 = crate::sps::parse_virtual_boundaries(
                r,
                "ph_hor",
                pps.pps_pic_height_in_luma_samples,
            )?;
        }
    }
    if pps.pps_output_flag_present_flag && !h.ph_non_ref_pic_flag {
        h.ph_pic_output_flag = r.read_bit()?;
    }
    if pps.pps_rpl_info_in_ph_flag {
        h.ref_pic_lists = Some(parse_ref_pic_lists(r, sps, pps)?);
    }
    let p = &sps.partition;
    if p.sps_partition_constraints_override_enabled_flag {
        h.ph_partition_constraints_override_flag = r.read_bit()?;
    }
    h.partition = sps_partition_constraints(sps);
    let b = PartitionBounds::of(sps);
    let (ctb_log2, min_cb_log2) = (b.ctb_log2, b.min_cb_log2);
    if h.ph_intra_slice_allowed_flag {
        let pc = &mut h.partition;
        if h.ph_partition_constraints_override_flag {
            parse_ph_intra_partition(r, pc, sps.dual_tree.qtbtt_dual_tree_intra_flag, &b)?;
        }
        let qt = pc.log2_diff_min_qt_min_cb_intra_slice_luma + min_cb_log2;
        let subdiv_max = 2 * (ctb_log2 - qt + pc.max_mtt_hierarchy_depth_intra_slice_luma);
        if pps.pps_cu_qp_delta_enabled_flag {
            h.ph_cu_qp_delta_subdiv_intra_slice =
                r.read_ue_in("ph_cu_qp_delta_subdiv_intra_slice", 0, subdiv_max)?;
        }
        if pps.pps_cu_chroma_qp_offset_list_enabled_flag {
            h.ph_cu_chroma_qp_offset_subdiv_intra_slice =
                r.read_ue_in("ph_cu_chroma_qp_offset_subdiv_intra_slice", 0, subdiv_max)?;
        }
    }
    if h.ph_inter_slice_allowed_flag {
        let pc = &mut h.partition;
        if h.ph_partition_constraints_override_flag {
            parse_ph_inter_partition(r, pc, &b)?;
        }
        let qt = pc.log2_diff_min_qt_min_cb_inter_slice + min_cb_log2;
        let subdiv_max = 2 * (ctb_log2 - qt + pc.max_mtt_hierarchy_depth_inter_slice);
        if pps.pps_cu_qp_delta_enabled_flag {
            h.ph_cu_qp_delta_subdiv_inter_slice =
                r.read_ue_in("ph_cu_qp_delta_subdiv_inter_slice", 0, subdiv_max)?;
        }
        if pps.pps_cu_chroma_qp_offset_list_enabled_flag {
            h.ph_cu_chroma_qp_offset_subdiv_inter_slice =
                r.read_ue_in("ph_cu_chroma_qp_offset_subdiv_inter_slice", 0, subdiv_max)?;
        }
        parse_ph_inter_tools(r, &mut h, sps, pps)?;
    }
    if pps.pps_qp_delta_info_in_ph_flag {
        h.ph_qp_delta = read_qp_delta(r, "ph_qp_delta", sps, pps)?;
    }
    if sps.sps_joint_cbcr_enabled_flag {
        h.ph_joint_cbcr_sign_flag = r.read_bit()?;
    }
    if sps.sps_sao_enabled_flag && pps.pps_sao_info_in_ph_flag {
        h.ph_sao_luma_enabled_flag = r.read_bit()?;
        if chroma {
            h.ph_sao_chroma_enabled_flag = r.read_bit()?;
        }
    }
    if pps.pps_dbf_info_in_ph_flag {
        h.ph_deblocking_params_present_flag = r.read_bit()?;
    }
    if h.ph_deblocking_params_present_flag {
        if !pps.pps_deblocking_filter_disabled_flag {
            h.deblocking.disabled_flag = r.read_bit()?;
        }
        if !h.deblocking.disabled_flag {
            parse_deblocking_offsets(r, pps, "ph", &mut h.deblocking)?;
        }
    } else {
        h.deblocking = pps_deblocking(pps);
    }
    if pps.pps_picture_header_extension_present_flag {
        let n = r.read_ue_in("ph_extension_length", 0, 256)?;
        for _ in 0..n {
            h.ph_extension_data_byte.push(r.read_bits(8)? as u8);
        }
    }
    Ok(h)
}

/// The partition constraints of the SPS, which a picture header inherits unless
/// `ph_partition_constraints_override_flag` is 1 (7.4.3.8).
fn sps_partition_constraints(sps: &Sps) -> PhPartition {
    let p = &sps.partition;
    let dt = &sps.dual_tree;
    PhPartition {
        log2_diff_min_qt_min_cb_intra_slice_luma: p
            .sps_log2_diff_min_qt_min_cb_intra_slice_luma
            .into(),
        max_mtt_hierarchy_depth_intra_slice_luma: dt
            .max_mtt_hierarchy_depth_intra_slice_luma
            .into(),
        log2_diff_max_bt_min_qt_intra_slice_luma: p
            .sps_log2_diff_max_bt_min_qt_intra_slice_luma
            .into(),
        log2_diff_max_tt_min_qt_intra_slice_luma: p
            .sps_log2_diff_max_tt_min_qt_intra_slice_luma
            .into(),
        log2_diff_min_qt_min_cb_intra_slice_chroma: p
            .sps_log2_diff_min_qt_min_cb_intra_slice_chroma
            .into(),
        max_mtt_hierarchy_depth_intra_slice_chroma: dt
            .max_mtt_hierarchy_depth_intra_slice_chroma
            .into(),
        log2_diff_max_bt_min_qt_intra_slice_chroma: p
            .sps_log2_diff_max_bt_min_qt_intra_slice_chroma
            .into(),
        log2_diff_max_tt_min_qt_intra_slice_chroma: p
            .sps_log2_diff_max_tt_min_qt_intra_slice_chroma
            .into(),
        log2_diff_min_qt_min_cb_inter_slice: p.sps_log2_diff_min_qt_min_cb_inter_slice.into(),
        max_mtt_hierarchy_depth_inter_slice: dt.max_mtt_hierarchy_depth_inter_slice.into(),
        log2_diff_max_bt_min_qt_inter_slice: p.sps_log2_diff_max_bt_min_qt_inter_slice.into(),
        log2_diff_max_tt_min_qt_inter_slice: p.sps_log2_diff_max_tt_min_qt_inter_slice.into(),
    }
}

/// Bounds of the picture header partition constraint ranges (7.4.3.8): `CtbLog2SizeY`,
/// `MinCbLog2SizeY`, `Min(6, CtbLog2SizeY)` and `2 * (CtbLog2SizeY - MinCbLog2SizeY)`.
#[derive(Clone, Copy)]
struct PartitionBounds {
    ctb_log2: u32,
    min_cb_log2: u32,
    max6: u32,
    mtt_max: u32,
}

impl PartitionBounds {
    fn of(sps: &Sps) -> Self {
        let ctb_log2 = sps.ctb_log2_size();
        let min_cb_log2 = u32::from(sps.sps_log2_min_luma_coding_block_size_minus2) + 2;
        Self {
            ctb_log2,
            min_cb_log2,
            max6: ctb_log2.min(6),
            mtt_max: 2 * (ctb_log2 - min_cb_log2),
        }
    }
}

/// The intra slice partition constraints of a picture header with
/// `ph_partition_constraints_override_flag` = 1 (7.3.2.8): luma, then chroma with a dual tree.
fn parse_ph_intra_partition(
    r: &mut BitReader,
    pc: &mut PhPartition,
    qtbtt_dual_tree_intra_flag: bool,
    b: &PartitionBounds,
) -> Result<()> {
    let PartitionBounds {
        ctb_log2,
        min_cb_log2,
        max6,
        mtt_max,
    } = *b;
    pc.log2_diff_min_qt_min_cb_intra_slice_luma = r.read_ue_in(
        "ph_log2_diff_min_qt_min_cb_intra_slice_luma",
        0,
        max6 - min_cb_log2,
    )?;
    pc.max_mtt_hierarchy_depth_intra_slice_luma =
        r.read_ue_in("ph_max_mtt_hierarchy_depth_intra_slice_luma", 0, mtt_max)?;
    if pc.max_mtt_hierarchy_depth_intra_slice_luma != 0 {
        let qt = pc.log2_diff_min_qt_min_cb_intra_slice_luma + min_cb_log2;
        let bt_max = if qtbtt_dual_tree_intra_flag {
            max6
        } else {
            ctb_log2
        };
        pc.log2_diff_max_bt_min_qt_intra_slice_luma = r.read_ue_in(
            "ph_log2_diff_max_bt_min_qt_intra_slice_luma",
            0,
            bt_max - qt,
        )?;
        pc.log2_diff_max_tt_min_qt_intra_slice_luma =
            r.read_ue_in("ph_log2_diff_max_tt_min_qt_intra_slice_luma", 0, max6 - qt)?;
    }
    if qtbtt_dual_tree_intra_flag {
        pc.log2_diff_min_qt_min_cb_intra_slice_chroma = r.read_ue_in(
            "ph_log2_diff_min_qt_min_cb_intra_slice_chroma",
            0,
            max6 - min_cb_log2,
        )?;
        pc.max_mtt_hierarchy_depth_intra_slice_chroma =
            r.read_ue_in("ph_max_mtt_hierarchy_depth_intra_slice_chroma", 0, mtt_max)?;
        if pc.max_mtt_hierarchy_depth_intra_slice_chroma != 0 {
            let qt = pc.log2_diff_min_qt_min_cb_intra_slice_chroma + min_cb_log2;
            pc.log2_diff_max_bt_min_qt_intra_slice_chroma = r.read_ue_in(
                "ph_log2_diff_max_bt_min_qt_intra_slice_chroma",
                0,
                max6 - qt,
            )?;
            pc.log2_diff_max_tt_min_qt_intra_slice_chroma = r.read_ue_in(
                "ph_log2_diff_max_tt_min_qt_intra_slice_chroma",
                0,
                max6 - qt,
            )?;
        }
    }
    Ok(())
}

/// The inter slice partition constraints of a picture header with
/// `ph_partition_constraints_override_flag` = 1 (7.3.2.8).
fn parse_ph_inter_partition(
    r: &mut BitReader,
    pc: &mut PhPartition,
    b: &PartitionBounds,
) -> Result<()> {
    let PartitionBounds {
        ctb_log2,
        min_cb_log2,
        max6,
        mtt_max,
    } = *b;
    pc.log2_diff_min_qt_min_cb_inter_slice = r.read_ue_in(
        "ph_log2_diff_min_qt_min_cb_inter_slice",
        0,
        max6 - min_cb_log2,
    )?;
    pc.max_mtt_hierarchy_depth_inter_slice =
        r.read_ue_in("ph_max_mtt_hierarchy_depth_inter_slice", 0, mtt_max)?;
    if pc.max_mtt_hierarchy_depth_inter_slice != 0 {
        let qt = pc.log2_diff_min_qt_min_cb_inter_slice + min_cb_log2;
        pc.log2_diff_max_bt_min_qt_inter_slice =
            r.read_ue_in("ph_log2_diff_max_bt_min_qt_inter_slice", 0, ctb_log2 - qt)?;
        pc.log2_diff_max_tt_min_qt_inter_slice =
            r.read_ue_in("ph_log2_diff_max_tt_min_qt_inter_slice", 0, max6 - qt)?;
    }
    Ok(())
}

/// The inter tools of a picture header that allows inter slices (7.3.2.8, inferences
/// 7.4.3.8): collocated picture, MMVD full-pel, `ph_mvd_l1_zero_flag`, BDOF/DMVR/PROF
/// disabling and the prediction weight table.
fn parse_ph_inter_tools(
    r: &mut BitReader,
    h: &mut PictureHeader,
    sps: &Sps,
    pps: &Pps,
) -> Result<()> {
    let rpl = h.ref_pic_lists.clone().unwrap_or_default();
    if sps.sps_temporal_mvp_enabled_flag {
        h.ph_temporal_mvp_enabled_flag = r.read_bit()?;
        if h.ph_temporal_mvp_enabled_flag && pps.pps_rpl_info_in_ph_flag {
            if rpl.num_ref_entries(1) > 0 {
                h.ph_collocated_from_l0_flag = r.read_bit()?;
            }
            let list = if h.ph_collocated_from_l0_flag { 0 } else { 1 };
            if rpl.num_ref_entries(list) > 1 {
                h.ph_collocated_ref_idx =
                    r.read_ue_in("ph_collocated_ref_idx", 0, rpl.num_ref_entries(list) - 1)?;
            }
        }
    }
    if sps.sps_mmvd_fullpel_only_enabled_flag {
        h.ph_mmvd_fullpel_only_flag = r.read_bit()?;
    }
    // 7.4.3.8 inferences of the flags below when not present.
    h.ph_mvd_l1_zero_flag = true;
    h.ph_bdof_disabled_flag = !sps.sps_bdof_enabled_flag;
    h.ph_dmvr_disabled_flag = !sps.sps_dmvr_enabled_flag;
    if !pps.pps_rpl_info_in_ph_flag || rpl.num_ref_entries(1) > 0 {
        h.ph_mvd_l1_zero_flag = r.read_bit()?;
        if sps.sps_bdof_control_present_in_ph_flag {
            h.ph_bdof_disabled_flag = r.read_bit()?;
        }
        if sps.sps_dmvr_control_present_in_ph_flag {
            h.ph_dmvr_disabled_flag = r.read_bit()?;
        }
    } else {
        h.ph_bdof_disabled_flag = true;
        h.ph_dmvr_disabled_flag = true;
    }
    h.ph_prof_disabled_flag = if sps.sps_prof_control_present_in_ph_flag {
        r.read_bit()?
    } else {
        !sps.sps_affine_prof_enabled_flag
    };
    if (pps.pps_weighted_pred_flag || pps.pps_weighted_bipred_flag) && pps.pps_wp_info_in_ph_flag {
        h.pred_weight_table = Some(parse_pred_weight_table(r, sps, pps, &rpl, [0, 0])?);
    }
    Ok(())
}

fn pps_deblocking(pps: &Pps) -> DeblockingParams {
    let mut d = DeblockingParams {
        disabled_flag: pps.pps_deblocking_filter_disabled_flag,
        ..DeblockingParams::default()
    };
    if !d.disabled_flag {
        d.luma_beta_offset_div2 = pps.pps_luma_beta_offset_div2.into();
        d.luma_tc_offset_div2 = pps.pps_luma_tc_offset_div2.into();
        d.cb_beta_offset_div2 = pps.pps_cb_beta_offset_div2.into();
        d.cb_tc_offset_div2 = pps.pps_cb_tc_offset_div2.into();
        d.cr_beta_offset_div2 = pps.pps_cr_beta_offset_div2.into();
        d.cr_tc_offset_div2 = pps.pps_cr_tc_offset_div2.into();
    }
    d
}

/// `ph_qp_delta` / `sh_qp_delta`: SliceQpY = 26 + pps_init_qp_minus26 + delta in
/// `-QpBdOffset..=63` (7.4.3.8, 7.4.8).
fn read_qp_delta(r: &mut BitReader, name: &str, sps: &Sps, pps: &Pps) -> Result<i32> {
    let init = 26 + i32::from(pps.pps_init_qp_minus26);
    r.read_se_in(name, -sps.qp_bd_offset() - init, 63 - init)
}

/// A picture header NAL unit RBSP (7.3.2.7) to its `rbsp_trailing_bits()`.
pub fn parse_picture_header(data: &[u8], ps: &ParameterSets) -> Result<PictureHeader> {
    let mut r = BitReader::new(data);
    let h = parse_picture_header_structure(&mut r, ps)?;
    r.expect_rbsp_trailing_bits(data, "picture header")?;
    Ok(h)
}

/// `slice_header()` (7.3.7.1) with the values derived from it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SliceHeader {
    pub sh_picture_header_in_slice_header_flag: bool,
    /// The picture header in the slice header (`sh_picture_header_in_slice_header_flag`).
    pub picture_header: Option<PictureHeader>,
    pub sh_subpic_id: u32,
    /// `CurrSubpicIdx`.
    pub curr_subpic_idx: usize,
    pub sh_slice_address: u32,
    pub sh_extra_bit: Vec<bool>,
    pub sh_num_tiles_in_slice_minus1: u32,
    pub sh_slice_type: SliceType,
    pub sh_no_output_of_prior_pics_flag: bool,
    pub alf: AlfParams,
    pub sh_lmcs_used_flag: bool,
    pub sh_explicit_scaling_list_used_flag: bool,
    /// `ref_pic_lists()` in the slice header (else the picture header's are in use).
    pub ref_pic_lists: Option<RefPicLists>,
    pub sh_num_ref_idx_active_override_flag: bool,
    pub sh_num_ref_idx_active_minus1: [u32; 2],
    /// `NumRefIdxActive` (7.4.8).
    pub num_ref_idx_active: [u32; 2],
    pub sh_cabac_init_flag: bool,
    pub sh_collocated_from_l0_flag: bool,
    pub sh_collocated_ref_idx: u32,
    pub pred_weight_table: Option<PredWeightTable>,
    pub sh_qp_delta: i32,
    pub sh_cb_qp_offset: i32,
    pub sh_cr_qp_offset: i32,
    pub sh_joint_cbcr_qp_offset: i32,
    pub sh_cu_chroma_qp_offset_enabled_flag: bool,
    pub sh_sao_luma_used_flag: bool,
    pub sh_sao_chroma_used_flag: bool,
    pub sh_deblocking_params_present_flag: bool,
    pub deblocking: DeblockingParams,
    pub sh_dep_quant_used_flag: bool,
    pub sh_sign_data_hiding_used_flag: bool,
    pub sh_ts_residual_coding_disabled_flag: bool,
    pub sh_ts_residual_coding_rice_idx_minus1: u32,
    pub sh_reverse_last_sig_coeff_flag: bool,
    pub sh_slice_header_extension_data_byte: Vec<u8>,
    /// `NumEntryPoints` (7.4.8).
    pub num_entry_points: u32,
    pub sh_entry_offset_len_minus1: u32,
    pub sh_entry_point_offset_minus1: Vec<u32>,
    /// `SliceQpY` (7.4.8).
    pub slice_qp_y: i32,
    /// `PicWidthInCtbsY` of the picture.
    pub pic_width_in_ctbs: u32,
    /// The slice's CTBs as rectangles in decoding order; [`SliceHeader::ctb_addrs`] expands
    /// them to `CtbAddrInCurrSlice`.
    pub ctb_rects: Vec<CtbRect>,
    /// Byte offset of `slice_data()` in the RBSP (after `byte_alignment()`).
    pub slice_data_byte_offset: usize,
}

impl SliceHeader {
    /// `CtbAddrInCurrSlice` (6.5.1, 7.4.8).
    pub fn ctb_addrs(&self) -> Vec<u32> {
        rect_ctb_addrs(&self.ctb_rects, self.pic_width_in_ctbs)
    }

    /// The picture header in effect: the one in this slice header, else `ph`.
    pub fn picture_header<'a>(
        &'a self,
        ph: Option<&'a PictureHeader>,
    ) -> Option<&'a PictureHeader> {
        self.picture_header.as_ref().or(ph)
    }
}

/// `NumEntryPoints` (7.4.8, eq. 145): a new tile, or a new CTB row with WPP.
fn num_entry_points(addrs: &[u32], tiles: &TileLayout, wpp: bool) -> u32 {
    let w = tiles.pic_width_in_ctbs;
    let mut n = 0;
    for pair in addrs.windows(2) {
        let (px, py) = (pair[0] % w, pair[0] / w);
        let (x, y) = (pair[1] % w, pair[1] / w);
        if tiles.tile_row_of(y) != tiles.tile_row_of(py)
            || tiles.tile_col_of(x) != tiles.tile_col_of(px)
            || (y != py && wpp)
        {
            n += 1;
        }
    }
    n
}

/// `sh_num_ref_idx_active_override_flag` and `sh_num_ref_idx_active_minus1[i]` (7.3.7.1), and
/// `NumRefIdxActive[i]` (7.4.8), checked against the reference picture lists.
fn parse_num_ref_idx_active(
    r: &mut BitReader,
    s: &mut SliceHeader,
    rpl: &RefPicLists,
    pps: &Pps,
) -> Result<()> {
    let ty = s.sh_slice_type;
    s.sh_num_ref_idx_active_override_flag = true;
    if (ty != SliceType::I && rpl.num_ref_entries(0) > 1)
        || (ty == SliceType::B && rpl.num_ref_entries(1) > 1)
    {
        s.sh_num_ref_idx_active_override_flag = r.read_bit()?;
        if s.sh_num_ref_idx_active_override_flag {
            let lists = if ty == SliceType::B { 2 } else { 1 };
            for (i, v) in s.sh_num_ref_idx_active_minus1[..lists]
                .iter_mut()
                .enumerate()
            {
                if rpl.num_ref_entries(i) > 1 {
                    *v = r.read_ue_in("sh_num_ref_idx_active_minus1", 0, 14)?;
                }
            }
        }
    }
    for i in 0..2 {
        if ty == SliceType::B || (ty == SliceType::P && i == 0) {
            s.num_ref_idx_active[i] = if s.sh_num_ref_idx_active_override_flag {
                s.sh_num_ref_idx_active_minus1[i] + 1
            } else {
                rpl.num_ref_entries(i)
                    .min(u32::from(pps.pps_num_ref_idx_default_active_minus1[i]) + 1)
            };
            if s.num_ref_idx_active[i] > rpl.num_ref_entries(i) {
                // 7.4.8: NumRefIdxActive[i] - 1 indexes RefPicList[i].
                return Err(invalid(format!(
                    "NumRefIdxActive[{i}] {} exceeds num_ref_entries {}",
                    s.num_ref_idx_active[i],
                    rpl.num_ref_entries(i)
                )));
            }
            if s.num_ref_idx_active[i] == 0 {
                return Err(invalid(format!(
                    "{ty:?} slice with no active reference in list {i}"
                )));
            }
        }
    }
    Ok(())
}

/// `sh_cabac_init_flag`, the collocated picture and `pred_weight_table()` of a P or B slice
/// (7.3.7.1), with the values the picture header gives when they are in it.
fn parse_sh_inter_params(
    r: &mut BitReader,
    s: &mut SliceHeader,
    ph: &PictureHeader,
    sps: &Sps,
    pps: &Pps,
    rpl: &RefPicLists,
) -> Result<()> {
    let ty = s.sh_slice_type;
    s.sh_collocated_from_l0_flag = true;
    if ty != SliceType::I {
        if pps.pps_cabac_init_present_flag {
            s.sh_cabac_init_flag = r.read_bit()?;
        }
        if ph.ph_temporal_mvp_enabled_flag {
            if !pps.pps_rpl_info_in_ph_flag {
                if ty == SliceType::B {
                    s.sh_collocated_from_l0_flag = r.read_bit()?;
                }
                let list = if s.sh_collocated_from_l0_flag { 0 } else { 1 };
                if s.num_ref_idx_active[list] > 1 {
                    s.sh_collocated_ref_idx =
                        r.read_ue_in("sh_collocated_ref_idx", 0, s.num_ref_idx_active[list] - 1)?;
                }
            } else {
                s.sh_collocated_from_l0_flag = ty != SliceType::B || ph.ph_collocated_from_l0_flag;
                s.sh_collocated_ref_idx = ph.ph_collocated_ref_idx;
            }
        }
        if !pps.pps_wp_info_in_ph_flag
            && ((pps.pps_weighted_pred_flag && ty == SliceType::P)
                || (pps.pps_weighted_bipred_flag && ty == SliceType::B))
        {
            s.pred_weight_table = Some(parse_pred_weight_table(
                r,
                sps,
                pps,
                rpl,
                s.num_ref_idx_active,
            )?);
        }
    }
    Ok(())
}

/// `sh_cb_qp_offset`, `sh_cr_qp_offset` and `sh_joint_cbcr_qp_offset` (7.3.7.1), each with
/// its sum with the PPS offset in -12..=12 (7.4.8).
fn parse_sh_chroma_qp_offsets(
    r: &mut BitReader,
    s: &mut SliceHeader,
    sps: &Sps,
    pps: &Pps,
) -> Result<()> {
    s.sh_cb_qp_offset = r.read_se_in("sh_cb_qp_offset", -12, 12)?;
    check_range(
        "pps_cb_qp_offset + sh_cb_qp_offset",
        (i32::from(pps.pps_cb_qp_offset) + s.sh_cb_qp_offset).into(),
        -12,
        12,
    )?;
    s.sh_cr_qp_offset = r.read_se_in("sh_cr_qp_offset", -12, 12)?;
    check_range(
        "pps_cr_qp_offset + sh_cr_qp_offset",
        (i32::from(pps.pps_cr_qp_offset) + s.sh_cr_qp_offset).into(),
        -12,
        12,
    )?;
    if sps.sps_joint_cbcr_enabled_flag {
        s.sh_joint_cbcr_qp_offset = r.read_se_in("sh_joint_cbcr_qp_offset", -12, 12)?;
        check_range(
            "pps_joint_cbcr_qp_offset_value + sh_joint_cbcr_qp_offset",
            (i32::from(pps.pps_joint_cbcr_qp_offset_value) + s.sh_joint_cbcr_qp_offset).into(),
            -12,
            12,
        )?;
    }
    Ok(())
}

/// `sh_dep_quant_used_flag` ... `sh_reverse_last_sig_coeff_flag` (7.3.7.1): the residual
/// coding tools of the slice.
fn parse_sh_residual_coding_flags(r: &mut BitReader, s: &mut SliceHeader, sps: &Sps) -> Result<()> {
    if sps.sps_dep_quant_enabled_flag {
        s.sh_dep_quant_used_flag = r.read_bit()?;
    }
    if sps.sps_sign_data_hiding_enabled_flag && !s.sh_dep_quant_used_flag {
        s.sh_sign_data_hiding_used_flag = r.read_bit()?;
    }
    if sps.sps_transform_skip_enabled_flag
        && !s.sh_dep_quant_used_flag
        && !s.sh_sign_data_hiding_used_flag
    {
        s.sh_ts_residual_coding_disabled_flag = r.read_bit()?;
    }
    if !s.sh_ts_residual_coding_disabled_flag && sps.sps_ts_residual_coding_rice_present_in_sh_flag
    {
        s.sh_ts_residual_coding_rice_idx_minus1 = r.read_bits(3)?;
    }
    if sps.sps_reverse_last_sig_coeff_enabled_flag {
        s.sh_reverse_last_sig_coeff_flag = r.read_bit()?;
    }
    Ok(())
}

/// The CTB rectangles of a slice (6.5.1): a rectangular slice of the PPS layout, or the
/// tiles in raster order from `sh_slice_address`.
fn slice_ctb_rects(
    s: &SliceHeader,
    pps: &Pps,
    slices: &[SliceLayout],
    tiles: &TileLayout,
) -> Result<Vec<CtbRect>> {
    if pps.pps_rect_slice_flag {
        slices
            .iter()
            .find(|l| {
                l.subpic_idx == s.curr_subpic_idx && l.subpic_level_slice_idx == s.sh_slice_address
            })
            .map(|l| l.rects.clone())
            .ok_or_else(|| {
                invalid(format!(
                    "sh_slice_address {} names no slice of subpicture {}",
                    s.sh_slice_address, s.curr_subpic_idx
                ))
            })
    } else {
        Ok(
            (s.sh_slice_address..=s.sh_slice_address + s.sh_num_tiles_in_slice_minus1)
                .map(|t| tiles.tile_rect(t))
                .collect(),
        )
    }
}

/// Parse a slice header from a coded slice NAL unit RBSP (7.3.7.1) to the `byte_alignment()`
/// before `slice_data()`. `ph` is the picture header of the current picture from a PH NAL
/// unit, if any; a slice header that carries its own picture header ignores it.
pub fn parse_slice_header(
    data: &[u8],
    nal_unit_type: NalUnitType,
    ph: Option<&PictureHeader>,
    ps: &ParameterSets,
) -> Result<SliceHeader> {
    let mut r = BitReader::new(data);
    let mut s = SliceHeader {
        sh_picture_header_in_slice_header_flag: r.read_bit()?,
        ..SliceHeader::default()
    };
    if s.sh_picture_header_in_slice_header_flag {
        s.picture_header = Some(parse_picture_header_structure(&mut r, ps)?);
    }
    let ph = match (&s.picture_header, ph) {
        (Some(h), _) => h.clone(),
        (None, Some(h)) => h.clone(),
        (None, None) => {
            return Err(invalid(
                "slice header without a picture header (no PH NAL unit before it)".to_string(),
            ))
        }
    };
    let (sps, pps) = ps.active(ph.ph_pic_parameter_set_id)?;
    let tiles = pps.tile_layout(sps);
    let slices = pps.slices(sps)?;
    if sps.sps_subpic_info_present_flag {
        s.sh_subpic_id = r.read_bits(sps.sps_subpic_id_len_minus1 + 1)?;
        s.curr_subpic_idx = pps
            .subpic_id_val(sps)
            .iter()
            .position(|id| *id == s.sh_subpic_id)
            .ok_or_else(|| {
                invalid(format!(
                    "sh_subpic_id {} names no subpicture",
                    s.sh_subpic_id
                ))
            })?;
    }
    let num_tiles = tiles.num_tiles_in_pic();
    let num_slices_in_subpic = slices
        .iter()
        .filter(|l| l.subpic_idx == s.curr_subpic_idx)
        .count() as u32;
    if pps.pps_rect_slice_flag && num_slices_in_subpic > 1 {
        s.sh_slice_address = r.read_u_in(
            "sh_slice_address",
            ceil_log2(num_slices_in_subpic) as u8,
            0,
            num_slices_in_subpic - 1,
        )?;
    } else if !pps.pps_rect_slice_flag && num_tiles > 1 {
        s.sh_slice_address = r.read_u_in(
            "sh_slice_address",
            ceil_log2(num_tiles) as u8,
            0,
            num_tiles - 1,
        )?;
    }
    for b in &sps.sps_extra_sh_bit_present_flag {
        if *b {
            s.sh_extra_bit.push(r.read_bit()?);
        }
    }
    if !pps.pps_rect_slice_flag && num_tiles - s.sh_slice_address > 1 {
        s.sh_num_tiles_in_slice_minus1 = r.read_ue_in(
            "sh_num_tiles_in_slice_minus1",
            0,
            num_tiles - 1 - s.sh_slice_address,
        )?;
    }
    s.sh_slice_type = if ph.ph_inter_slice_allowed_flag {
        SliceType::from_ue(r.read_ue_in("sh_slice_type", 0, 2)?)
    } else {
        SliceType::I
    };
    if !ph.ph_intra_slice_allowed_flag && s.sh_slice_type == SliceType::I {
        return Err(invalid(
            "sh_slice_type is I in a picture with ph_intra_slice_allowed_flag 0".to_string(),
        ));
    }
    if nal_unit_type.is_irap()
        && sps.sps_video_parameter_set_id == 0
        && s.sh_slice_type != SliceType::I
    {
        // 7.4.8: with one layer, IRAP slices are I slices.
        return Err(invalid(format!(
            "sh_slice_type {:?} in an IRAP picture",
            s.sh_slice_type
        )));
    }
    if matches!(
        nal_unit_type,
        NalUnitType::IdrWRadl | NalUnitType::IdrNLp | NalUnitType::CraNut | NalUnitType::GdrNut
    ) {
        s.sh_no_output_of_prior_pics_flag = r.read_bit()?;
    }
    if sps.alf.alf_enabled_flag {
        s.alf = if pps.pps_alf_info_in_ph_flag {
            ph.alf.clone()
        } else {
            parse_alf(&mut r, sps)?
        };
    }
    if s.sh_picture_header_in_slice_header_flag {
        s.sh_lmcs_used_flag = ph.ph_lmcs_enabled_flag;
        s.sh_explicit_scaling_list_used_flag = ph.ph_explicit_scaling_list_enabled_flag;
    } else {
        if ph.ph_lmcs_enabled_flag {
            s.sh_lmcs_used_flag = r.read_bit()?;
        }
        if ph.ph_explicit_scaling_list_enabled_flag {
            s.sh_explicit_scaling_list_used_flag = r.read_bit()?;
        }
    }
    let idr = matches!(nal_unit_type, NalUnitType::IdrWRadl | NalUnitType::IdrNLp);
    if !pps.pps_rpl_info_in_ph_flag && (!idr || sps.sps_idr_rpl_present_flag) {
        s.ref_pic_lists = Some(parse_ref_pic_lists(&mut r, sps, pps)?);
    }
    let rpl = s
        .ref_pic_lists
        .clone()
        .or_else(|| ph.ref_pic_lists.clone())
        .unwrap_or_default();
    parse_num_ref_idx_active(&mut r, &mut s, &rpl, pps)?;
    parse_sh_inter_params(&mut r, &mut s, &ph, sps, pps, &rpl)?;
    let init = 26 + i32::from(pps.pps_init_qp_minus26);
    s.sh_qp_delta = if pps.pps_qp_delta_info_in_ph_flag {
        ph.ph_qp_delta
    } else {
        read_qp_delta(&mut r, "sh_qp_delta", sps, pps)?
    };
    s.slice_qp_y = init + s.sh_qp_delta;
    if pps.pps_slice_chroma_qp_offsets_present_flag {
        parse_sh_chroma_qp_offsets(&mut r, &mut s, sps, pps)?;
    }
    if pps.pps_cu_chroma_qp_offset_list_enabled_flag {
        s.sh_cu_chroma_qp_offset_enabled_flag = r.read_bit()?;
    }
    let chroma = sps.sps_chroma_format_idc != ChromaFormat::Monochrome;
    if sps.sps_sao_enabled_flag && !pps.pps_sao_info_in_ph_flag {
        s.sh_sao_luma_used_flag = r.read_bit()?;
        if chroma {
            s.sh_sao_chroma_used_flag = r.read_bit()?;
        }
    } else {
        s.sh_sao_luma_used_flag = ph.ph_sao_luma_enabled_flag;
        s.sh_sao_chroma_used_flag = ph.ph_sao_chroma_enabled_flag;
    }
    if pps.pps_deblocking_filter_override_enabled_flag && !pps.pps_dbf_info_in_ph_flag {
        s.sh_deblocking_params_present_flag = r.read_bit()?;
    }
    if s.sh_deblocking_params_present_flag {
        if !pps.pps_deblocking_filter_disabled_flag {
            s.deblocking.disabled_flag = r.read_bit()?;
        }
        if !s.deblocking.disabled_flag {
            parse_deblocking_offsets(&mut r, pps, "sh", &mut s.deblocking)?;
        }
    } else {
        s.deblocking = ph.deblocking;
    }
    parse_sh_residual_coding_flags(&mut r, &mut s, sps)?;
    if pps.pps_slice_header_extension_present_flag {
        let n = r.read_ue_in("sh_slice_header_extension_length", 0, 256)?;
        for _ in 0..n {
            s.sh_slice_header_extension_data_byte
                .push(r.read_bits(8)? as u8);
        }
    }
    // The slice's CTBs (6.5.1): a rectangular slice of the PPS layout, or tiles in raster
    // order from sh_slice_address.
    s.pic_width_in_ctbs = tiles.pic_width_in_ctbs;
    s.ctb_rects = slice_ctb_rects(&s, pps, &slices, &tiles)?;
    let addrs = s.ctb_addrs();
    s.num_entry_points = num_entry_points(&addrs, &tiles, sps.sps_entropy_coding_sync_enabled_flag);
    if sps.sps_entry_point_offsets_present_flag && s.num_entry_points > 0 {
        s.sh_entry_offset_len_minus1 = r.read_ue_in("sh_entry_offset_len_minus1", 0, 31)?;
        let bits = s.sh_entry_offset_len_minus1 as u8 + 1;
        for _ in 0..s.num_entry_points {
            s.sh_entry_point_offset_minus1.push(r.read_bits(bits)?);
        }
    }
    r.read_byte_alignment()?;
    s.slice_data_byte_offset = (r.position() / 8) as usize;
    if s.slice_data_byte_offset >= data.len() {
        return Err(invalid("slice header leaves no slice_data()".to_string()));
    }
    Ok(s)
}
