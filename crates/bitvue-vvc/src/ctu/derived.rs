//! The slice-level values the CTU parse derives from the parameter sets and the slice
//! header (7.4.8): the partition limits of the slice type, merge candidate counts, the
//! quantization group sizes, `RefIdxSymL0/L1` and `NoBackwardPredFlag`.

use super::{Derived, SliceInput};
use crate::slice::SliceType;
use crate::sps::sub_width_height_c;

pub(super) fn derive(inp: &SliceInput) -> Derived {
    let (sps, pps, ph, sh) = (inp.sps, inp.pps, inp.ph, inp.sh);
    let min_cb_log2 = u32::from(sps.sps_log2_min_luma_coding_block_size_minus2) + 2;
    let p = &ph.partition;
    let (min_qt, max_bt, max_tt, max_mtt_depth) = if sh.sh_slice_type == SliceType::I {
        let qt = [
            min_cb_log2 + p.log2_diff_min_qt_min_cb_intra_slice_luma,
            min_cb_log2 + p.log2_diff_min_qt_min_cb_intra_slice_chroma,
        ];
        (
            qt.map(|q| 1 << q.min(31)),
            [
                1u32 << (qt[0] + p.log2_diff_max_bt_min_qt_intra_slice_luma).min(31),
                1u32 << (qt[1] + p.log2_diff_max_bt_min_qt_intra_slice_chroma).min(31),
            ],
            [
                1u32 << (qt[0] + p.log2_diff_max_tt_min_qt_intra_slice_luma).min(31),
                1u32 << (qt[1] + p.log2_diff_max_tt_min_qt_intra_slice_chroma).min(31),
            ],
            [
                p.max_mtt_hierarchy_depth_intra_slice_luma,
                p.max_mtt_hierarchy_depth_intra_slice_chroma,
            ],
        )
    } else {
        let qt = min_cb_log2 + p.log2_diff_min_qt_min_cb_inter_slice;
        (
            [1 << qt.min(31); 2],
            [1u32 << (qt + p.log2_diff_max_bt_min_qt_inter_slice).min(31); 2],
            [1u32 << (qt + p.log2_diff_max_tt_min_qt_inter_slice).min(31); 2],
            [p.max_mtt_hierarchy_depth_inter_slice; 2],
        )
    };
    let max_num_merge_cand = sps.max_num_merge_cand();
    let max_num_gpm_merge_cand = if !sps.sps_gpm_enabled_flag {
        0
    } else if max_num_merge_cand >= 3 {
        max_num_merge_cand
            .saturating_sub(u32::from(sps.sps_max_num_merge_cand_minus_max_num_gpm_cand))
    } else {
        2
    };
    let max_num_subblock_merge_cand = if sps.sps_affine_enabled_flag {
        5u32.saturating_sub(u32::from(sps.sps_five_minus_max_num_subblock_merge_cand))
    } else {
        u32::from(sps.sps_sbtmvp_enabled_flag && ph.ph_temporal_mvp_enabled_flag)
    };
    let (ref_idx_sym, no_backward_pred) = ref_pocs(inp);
    let (sub_wc, sub_hc) = sub_width_height_c(sps.sps_chroma_format_idc);
    let is_i = sh.sh_slice_type == SliceType::I;
    Derived {
        pic_w: pps.pps_pic_width_in_luma_samples,
        pic_h: pps.pps_pic_height_in_luma_samples,
        ctb_log2: sps.ctb_log2_size(),
        min_cb: 1 << min_cb_log2,
        min_qt,
        max_bt,
        max_tt,
        max_mtt_depth,
        max_num_merge_cand,
        max_num_ibc_merge_cand: 6u32
            .saturating_sub(u32::from(sps.sps_six_minus_max_num_ibc_merge_cand)),
        max_num_gpm_merge_cand,
        max_num_subblock_merge_cand,
        ref_idx_sym,
        no_backward_pred,
        sub_wc,
        sub_hc,
        max_tb: if sps.sps_max_luma_transform_size_64_flag {
            64
        } else {
            32
        },
        max_ts: 1 << (u32::from(sps.sps_log2_transform_skip_max_size_minus2) + 2).min(5),
        dqp_subdiv: if is_i {
            ph.ph_cu_qp_delta_subdiv_intra_slice
        } else {
            ph.ph_cu_qp_delta_subdiv_inter_slice
        },
        cqo_subdiv: if is_i {
            ph.ph_cu_chroma_qp_offset_subdiv_intra_slice
        } else {
            ph.ph_cu_chroma_qp_offset_subdiv_inter_slice
        },
        dual_i: is_i && sps.dual_tree.qtbtt_dual_tree_intra_flag,
    }
}

/// `RefIdxSymL0/L1` (7.4.8, the closest short-term references before and after the current
/// picture) and `NoBackwardPredFlag` (8.5.? : no reference after the current picture), from
/// the POC differences of the active reference entries (8.3.2). Short-term and inter-layer
/// entries are relative to the current POC; a long-term entry without
/// `delta_poc_msb_cycle_present_flag` is not, so the values it decides are `None`.
fn ref_pocs(inp: &SliceInput) -> (Option<[i32; 2]>, Option<bool>) {
    let (sps, sh, ph) = (inp.sps, inp.sh, inp.ph);
    if sh.sh_slice_type == SliceType::I {
        return (Some([-1, -1]), Some(true));
    }
    let Some(rpl) = sh.ref_pic_lists.as_ref() else {
        return (None, None);
    };
    let max_lsb = i64::from(sps.max_poc_lsb());
    let poc_lsb = i64::from(ph.ph_pic_order_cnt_lsb);
    let weighted = sps.sps_weighted_pred_flag || sps.sps_weighted_bipred_flag;
    // Per list: (POC - current POC, long-term) of each active entry.
    let mut lists: [Vec<(Option<i64>, bool)>; 2] = [Vec::new(), Vec::new()];
    for (lx, out) in lists.iter_mut().enumerate() {
        let st = &rpl.lists[lx];
        let mut base = 0i64;
        let mut lt_j = 0usize;
        let mut prev_msb = 0i64;
        for (i, e) in st.entries.iter().enumerate() {
            let v = if e.inter_layer_ref_pic_flag {
                (Some(0), true)
            } else if e.st_ref_pic_flag {
                let abs = i64::from(e.abs_delta_poc_st) + i64::from(!(weighted && i != 0));
                base += if e.strp_entry_sign_flag { -abs } else { abs };
                (Some(base), false)
            } else {
                let lsb = if st.ltrp_in_header_flag {
                    rpl.poc_lsb_lt[lx].get(lt_j).copied().map(i64::from)
                } else {
                    e.rpls_poc_lsb_lt.map(i64::from)
                };
                let present = rpl.delta_poc_msb_cycle_present_flag[lx].get(lt_j) == Some(&true);
                let rel = if present {
                    let d = i64::from(rpl.delta_poc_msb_cycle_lt[lx][lt_j]) + prev_msb;
                    prev_msb = d;
                    lsb.map(|l| l - d * max_lsb - poc_lsb)
                } else {
                    None
                };
                lt_j += 1;
                (rel, true)
            };
            out.push(v);
        }
        out.truncate(sh.num_ref_idx_active[lx] as usize);
    }
    let no_backward = lists
        .iter()
        .flatten()
        .try_fold(true, |acc, (d, _)| d.map(|d| acc && d <= 0));
    if sh.sh_slice_type != SliceType::B {
        return (Some([-1, -1]), no_backward);
    }
    // ffmpeg/VTM order: closest forward in L0 and backward in L1, else the reverse.
    let find = |lx: usize, forward: bool| -> i32 {
        let mut idx = -1i32;
        let mut best = 0i64;
        for (i, (d, lt)) in lists[lx].iter().enumerate() {
            let (Some(d), false) = (d, lt) else { continue };
            let diff = -d; // current - reference
            let better = if forward {
                diff > 0 && (idx < 0 || diff < best)
            } else {
                diff < 0 && (idx < 0 || diff > best)
            };
            if better {
                idx = i as i32;
                best = diff;
            }
        }
        idx
    };
    let mut sym = [find(0, true), find(1, false)];
    if sym[0] < 0 || sym[1] < 0 {
        sym = [find(0, false), find(1, true)];
    }
    (Some(sym), no_backward)
}
