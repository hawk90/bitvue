//! `initValue` and `shiftIdx` (H.266 9.3.2.2, Tables 51-127) of the context variables the CTU
//! parser uses (`ctu.rs`): one flat array per `initType`, each syntax element at its offset
//! with its `ctxInc` range (Table 132).
//!
//! The values are those of the spec tables in `initType` order 0 (I), 1, 2 (9.3.2.2: P uses
//! 1 and B 2, swapped by `sh_cabac_init_flag`); the test below checks every one against the
//! VTM reference decoder's tables, which are ordered B, P, I.
#![allow(dead_code)]

/// `alf_ctb_flag`: 9 contexts.
pub(crate) const ALF_CTB_FLAG: usize = 0;
/// `alf_use_aps_flag`: 1 context.
pub(crate) const ALF_USE_APS_FLAG: usize = 9;
/// `alf_ctb_cc_cb_idc`: 3 contexts.
pub(crate) const ALF_CTB_CC_CB_IDC: usize = 10;
/// `alf_ctb_cc_cr_idc`: 3 contexts.
pub(crate) const ALF_CTB_CC_CR_IDC: usize = 13;
/// `alf_ctb_filter_alt_idx`: 2 contexts.
pub(crate) const ALF_CTB_FILTER_ALT_IDX: usize = 16;
/// `sao_merge_left_flag and sao_merge_up_flag`: 1 context.
pub(crate) const SAO_MERGE_FLAG: usize = 18;
/// `sao_type_idx_luma and sao_type_idx_chroma`: 1 context.
pub(crate) const SAO_TYPE_IDX: usize = 19;
/// `split_cu_flag`: 9 contexts.
pub(crate) const SPLIT_CU_FLAG: usize = 20;
/// `split_qt_flag`: 6 contexts.
pub(crate) const SPLIT_QT_FLAG: usize = 29;
/// `mtt_split_cu_vertical_flag`: 5 contexts.
pub(crate) const MTT_SPLIT_CU_VERTICAL_FLAG: usize = 35;
/// `mtt_split_cu_binary_flag`: 4 contexts.
pub(crate) const MTT_SPLIT_CU_BINARY_FLAG: usize = 40;
/// `non_inter_flag`: 2 contexts.
pub(crate) const NON_INTER_FLAG: usize = 44;
/// `cu_skip_flag`: 3 contexts.
pub(crate) const CU_SKIP_FLAG: usize = 46;
/// `pred_mode_ibc_flag`: 3 contexts.
pub(crate) const PRED_MODE_IBC_FLAG: usize = 49;
/// `pred_mode_flag`: 2 contexts.
pub(crate) const PRED_MODE_FLAG: usize = 52;
/// `pred_mode_plt_flag`: 1 context.
pub(crate) const PRED_MODE_PLT_FLAG: usize = 54;
/// `general_merge_flag`: 1 context.
pub(crate) const GENERAL_MERGE_FLAG: usize = 55;
/// `inter_pred_idc`: 6 contexts.
pub(crate) const INTER_PRED_IDC: usize = 56;
/// `inter_affine_flag`: 3 contexts.
pub(crate) const INTER_AFFINE_FLAG: usize = 62;
/// `cu_affine_type_flag`: 1 context.
pub(crate) const CU_AFFINE_TYPE_FLAG: usize = 65;
/// `sym_mvd_flag`: 1 context.
pub(crate) const SYM_MVD_FLAG: usize = 66;
/// `ref_idx_l0 and ref_idx_l1`: 2 contexts.
pub(crate) const REF_IDX: usize = 67;
/// `mvp_l0_flag and mvp_l1_flag`: 1 context.
pub(crate) const MVP_FLAG: usize = 69;
/// `amvr_flag`: 2 contexts.
pub(crate) const AMVR_FLAG: usize = 70;
/// `amvr_precision_idx`: 3 contexts.
pub(crate) const AMVR_PRECISION_IDX: usize = 72;
/// `bcw_idx`: 1 context.
pub(crate) const BCW_IDX: usize = 75;
/// `cu_coded_flag`: 1 context.
pub(crate) const CU_CODED_FLAG: usize = 76;
/// `regular_merge_flag`: 2 contexts.
pub(crate) const REGULAR_MERGE_FLAG: usize = 77;
/// `mmvd_merge_flag`: 1 context.
pub(crate) const MMVD_MERGE_FLAG: usize = 79;
/// `mmvd_cand_flag`: 1 context.
pub(crate) const MMVD_CAND_FLAG: usize = 80;
/// `mmvd_distance_idx`: 1 context.
pub(crate) const MMVD_DISTANCE_IDX: usize = 81;
/// `ciip_flag`: 1 context.
pub(crate) const CIIP_FLAG: usize = 82;
/// `merge_subblock_flag`: 3 contexts.
pub(crate) const MERGE_SUBBLOCK_FLAG: usize = 83;
/// `merge_subblock_idx`: 1 context.
pub(crate) const MERGE_SUBBLOCK_IDX: usize = 86;
/// `merge_idx, merge_gpm_idx0, and merge_gpm_idx1`: 1 context.
pub(crate) const MERGE_IDX: usize = 87;
/// `abs_mvd_greater0_flag`: 1 context.
pub(crate) const ABS_MVD_GREATER0_FLAG: usize = 88;
/// `abs_mvd_greater1_flag`: 1 context.
pub(crate) const ABS_MVD_GREATER1_FLAG: usize = 89;
/// Number of context variables kept by the CTU parser.
pub(crate) const NUM_CTX: usize = 90;
/// `initValue` by `initType` 0..=2 (9.3.2.2, Tables 51 ff.), in the order of the offsets above.
pub(crate) const INIT_VALUE: [[u8; NUM_CTX]; 3] = [
    [
        62, 39, 39, 54, 39, 39, 31, 39, 39, 46, 18, 30, 31, 18, 30, 31, 11, 11, 60, 13, 19, 28, 38,
        27, 29, 38, 20, 30, 31, 27, 6, 15, 25, 19, 37, 43, 42, 29, 27, 44, 36, 45, 36, 45, 35, 35,
        0, 26, 28, 17, 42, 36, 35, 35, 25, 26, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35,
        42, 35, 35, 35, 34, 35, 35, 6, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 34, 14, 45,
    ],
    [
        13, 23, 46, 4, 61, 54, 19, 46, 54, 46, 18, 21, 38, 18, 21, 38, 20, 12, 60, 5, 11, 35, 53,
        12, 6, 30, 13, 15, 31, 20, 14, 23, 18, 19, 6, 43, 35, 37, 34, 52, 43, 37, 21, 22, 25, 12,
        57, 59, 45, 0, 57, 44, 40, 35, 0, 21, 7, 6, 5, 12, 4, 40, 12, 13, 14, 35, 28, 20, 35, 34,
        59, 58, 60, 48, 60, 4, 5, 38, 7, 26, 43, 60, 57, 48, 57, 44, 5, 20, 44, 43,
    ],
    [
        33, 52, 46, 25, 61, 54, 25, 61, 54, 46, 25, 35, 38, 25, 28, 38, 11, 26, 2, 2, 18, 27, 15,
        18, 28, 45, 26, 7, 23, 26, 36, 38, 18, 34, 21, 43, 42, 37, 42, 44, 28, 29, 28, 29, 25, 20,
        57, 60, 46, 0, 43, 45, 40, 35, 17, 6, 14, 13, 5, 4, 3, 40, 19, 13, 6, 35, 28, 5, 35, 34,
        59, 50, 38, 26, 60, 5, 12, 46, 15, 25, 43, 59, 57, 25, 58, 45, 4, 18, 51, 36,
    ],
];
/// `shiftIdx` (9.3.2.2), in the order of the offsets above.
pub(crate) const SHIFT_IDX: [u8; NUM_CTX] = [
    0, 0, 0, 4, 0, 0, 1, 0, 0, 0, 4, 1, 4, 4, 1, 4, 0, 0, 0, 4, 12, 13, 8, 8, 13, 12, 5, 9, 9, 0,
    8, 8, 12, 12, 8, 9, 8, 9, 8, 5, 12, 13, 12, 13, 1, 0, 5, 4, 8, 1, 5, 8, 5, 1, 1, 4, 0, 0, 1, 4,
    4, 0, 4, 0, 0, 4, 5, 0, 4, 12, 0, 0, 4, 5, 0, 1, 4, 5, 5, 4, 10, 0, 1, 4, 4, 4, 0, 4, 9, 5,
];

/// `initType` of a slice (9.3.2.2): 0 for I; P 1 and B 2, exchanged when `sh_cabac_init_flag`.
pub(crate) fn init_type(slice_type: crate::slice::SliceType, cabac_init_flag: bool) -> usize {
    use crate::slice::SliceType;
    match (slice_type, cabac_init_flag) {
        (SliceType::I, _) => 0,
        (SliceType::P, false) | (SliceType::B, true) => 1,
        (SliceType::P, true) | (SliceType::B, false) => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VTM 24.0 `Contexts.cpp` rows (B, P, I, shiftIdx) per syntax element, VTM's
    /// `ImvFlag` set split into `amvr_flag` (VTM indices 0, 2) and `amvr_precision_idx`
    /// (4, 1, 3), `Mvd` into the two `abs_mvd_greater` flags and `CcAlfFilterControlFlag`
    /// into Cb (0..3) and Cr (3..6).
    const VTM: &[(usize, &[&[u8]])] = &[
        (
            ALF_CTB_FLAG,
            &[
                &[33, 52, 46, 25, 61, 54, 25, 61, 54],
                &[13, 23, 46, 4, 61, 54, 19, 46, 54],
                &[62, 39, 39, 54, 39, 39, 31, 39, 39],
                &[0, 0, 0, 4, 0, 0, 1, 0, 0],
            ],
        ),
        (ALF_USE_APS_FLAG, &[&[46], &[46], &[46], &[0]]),
        (
            ALF_CTB_CC_CB_IDC,
            &[&[25, 35, 38], &[18, 21, 38], &[18, 30, 31], &[4, 1, 4]],
        ),
        (
            ALF_CTB_CC_CR_IDC,
            &[&[25, 28, 38], &[18, 21, 38], &[18, 30, 31], &[4, 1, 4]],
        ),
        (
            ALF_CTB_FILTER_ALT_IDX,
            &[&[11, 26], &[20, 12], &[11, 11], &[0, 0]],
        ),
        (SAO_MERGE_FLAG, &[&[2], &[60], &[60], &[0]]),
        (SAO_TYPE_IDX, &[&[2], &[5], &[13], &[4]]),
        (
            SPLIT_CU_FLAG,
            &[
                &[18, 27, 15, 18, 28, 45, 26, 7, 23],
                &[11, 35, 53, 12, 6, 30, 13, 15, 31],
                &[19, 28, 38, 27, 29, 38, 20, 30, 31],
                &[12, 13, 8, 8, 13, 12, 5, 9, 9],
            ],
        ),
        (
            SPLIT_QT_FLAG,
            &[
                &[26, 36, 38, 18, 34, 21],
                &[20, 14, 23, 18, 19, 6],
                &[27, 6, 15, 25, 19, 37],
                &[0, 8, 8, 12, 12, 8],
            ],
        ),
        (
            MTT_SPLIT_CU_VERTICAL_FLAG,
            &[
                &[43, 42, 37, 42, 44],
                &[43, 35, 37, 34, 52],
                &[43, 42, 29, 27, 44],
                &[9, 8, 9, 8, 5],
            ],
        ),
        (
            MTT_SPLIT_CU_BINARY_FLAG,
            &[
                &[28, 29, 28, 29],
                &[43, 37, 21, 22],
                &[36, 45, 36, 45],
                &[12, 13, 12, 13],
            ],
        ),
        (NON_INTER_FLAG, &[&[25, 20], &[25, 12], &[35, 35], &[1, 0]]),
        (
            CU_SKIP_FLAG,
            &[&[57, 60, 46], &[57, 59, 45], &[0, 26, 28], &[5, 4, 8]],
        ),
        (
            PRED_MODE_IBC_FLAG,
            &[&[0, 43, 45], &[0, 57, 44], &[17, 42, 36], &[1, 5, 8]],
        ),
        (PRED_MODE_FLAG, &[&[40, 35], &[40, 35], &[35, 35], &[5, 1]]),
        (PRED_MODE_PLT_FLAG, &[&[17], &[0], &[25], &[1]]),
        (GENERAL_MERGE_FLAG, &[&[6], &[21], &[26], &[4]]),
        (
            INTER_PRED_IDC,
            &[
                &[14, 13, 5, 4, 3, 40],
                &[7, 6, 5, 12, 4, 40],
                &[35, 35, 35, 35, 35, 35],
                &[0, 0, 1, 4, 4, 0],
            ],
        ),
        (
            INTER_AFFINE_FLAG,
            &[&[19, 13, 6], &[12, 13, 14], &[35, 35, 35], &[4, 0, 0]],
        ),
        (CU_AFFINE_TYPE_FLAG, &[&[35], &[35], &[35], &[4]]),
        (SYM_MVD_FLAG, &[&[28], &[28], &[35], &[5]]),
        (REF_IDX, &[&[5, 35], &[20, 35], &[35, 35], &[0, 4]]),
        (MVP_FLAG, &[&[34], &[34], &[42], &[12]]),
        (AMVR_FLAG, &[&[59, 50], &[59, 58], &[35, 35], &[0, 0]]),
        (
            AMVR_PRECISION_IDX,
            &[&[38, 26, 60], &[60, 48, 60], &[35, 34, 35], &[4, 5, 0]],
        ),
        (BCW_IDX, &[&[5], &[4], &[35], &[1]]),
        (CU_CODED_FLAG, &[&[12], &[5], &[6], &[4]]),
        (
            REGULAR_MERGE_FLAG,
            &[&[46, 15], &[38, 7], &[35, 35], &[5, 5]],
        ),
        (MMVD_MERGE_FLAG, &[&[25], &[26], &[35], &[4]]),
        (MMVD_CAND_FLAG, &[&[43], &[43], &[35], &[10]]),
        (MMVD_DISTANCE_IDX, &[&[59], &[60], &[35], &[0]]),
        (CIIP_FLAG, &[&[57], &[57], &[35], &[1]]),
        (
            MERGE_SUBBLOCK_FLAG,
            &[&[25, 58, 45], &[48, 57, 44], &[35, 35, 35], &[4, 4, 4]],
        ),
        (MERGE_SUBBLOCK_IDX, &[&[4], &[5], &[35], &[0]]),
        (MERGE_IDX, &[&[18], &[20], &[34], &[4]]),
        (ABS_MVD_GREATER0_FLAG, &[&[51], &[44], &[14], &[9]]),
        (ABS_MVD_GREATER1_FLAG, &[&[36], &[43], &[45], &[5]]),
    ];

    #[test]
    fn tables_equal_vtm() {
        let mut covered = [false; NUM_CTX];
        for (off, rows) in VTM {
            let n = rows[0].len();
            for k in 0..n {
                // VTM row 0 is B (initType 2), row 1 P (1), row 2 I (0).
                for (row, init_type) in [(0, 2), (1, 1), (2, 0)] {
                    assert_eq!(
                        INIT_VALUE[init_type][off + k],
                        rows[row][k],
                        "initValue ctx {} initType {init_type}",
                        off + k
                    );
                }
                assert_eq!(SHIFT_IDX[off + k], rows[3][k], "shiftIdx ctx {}", off + k);
                assert!(!covered[off + k]);
                covered[off + k] = true;
            }
        }
        assert!(covered.iter().all(|c| *c), "every context is checked");
    }

    #[test]
    fn init_type_follows_9_3_2_2() {
        use crate::slice::SliceType;
        assert_eq!(init_type(SliceType::I, false), 0);
        assert_eq!(init_type(SliceType::I, true), 0);
        assert_eq!(init_type(SliceType::P, false), 1);
        assert_eq!(init_type(SliceType::P, true), 2);
        assert_eq!(init_type(SliceType::B, false), 2);
        assert_eq!(init_type(SliceType::B, true), 1);
    }
}
