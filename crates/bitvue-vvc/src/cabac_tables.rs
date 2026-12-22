//! `initValue` and `shiftIdx` (H.266 9.3.2.2, Tables 51-127) of every context variable of
//! `slice_data()` (`ctu`): one flat array per `initType`, each syntax element at its offset
//! with its `ctxInc` range (Table 132).
//!
//! The values are in `initType` order 0 (I), 1, 2 (9.3.2.2: P uses 1 and B 2, swapped by
//! `sh_cabac_init_flag`), and per element in the standard's `ctxInc` order. `ctu::table_tests`
//! checks every one against the VTM reference decoder's tables
//! (`tests/fixtures/vvc_cabac_tables.txt`).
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
/// `sao_merge_flag`: 1 context.
pub(crate) const SAO_MERGE_FLAG: usize = 18;
/// `sao_type_idx`: 1 context.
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
/// `ref_idx`: 2 contexts.
pub(crate) const REF_IDX: usize = 67;
/// `mvp_flag`: 1 context.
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
/// `merge_idx`: 1 context.
pub(crate) const MERGE_IDX: usize = 87;
/// `abs_mvd_greater0_flag`: 1 context.
pub(crate) const ABS_MVD_GREATER0_FLAG: usize = 88;
/// `abs_mvd_greater1_flag`: 1 context.
pub(crate) const ABS_MVD_GREATER1_FLAG: usize = 89;
/// `cu_act_enabled_flag`: 1 context.
pub(crate) const CU_ACT_ENABLED_FLAG: usize = 90;
/// `intra_bdpcm_luma_flag`: 1 context.
pub(crate) const INTRA_BDPCM_LUMA_FLAG: usize = 91;
/// `intra_bdpcm_luma_dir_flag`: 1 context.
pub(crate) const INTRA_BDPCM_LUMA_DIR_FLAG: usize = 92;
/// `intra_bdpcm_chroma_flag`: 1 context.
pub(crate) const INTRA_BDPCM_CHROMA_FLAG: usize = 93;
/// `intra_bdpcm_chroma_dir_flag`: 1 context.
pub(crate) const INTRA_BDPCM_CHROMA_DIR_FLAG: usize = 94;
/// `intra_mip_flag`: 4 contexts.
pub(crate) const INTRA_MIP_FLAG: usize = 95;
/// `intra_luma_ref_idx`: 2 contexts.
pub(crate) const INTRA_LUMA_REF_IDX: usize = 99;
/// `intra_subpartitions_mode_flag`: 1 context.
pub(crate) const INTRA_SUBPARTITIONS_MODE_FLAG: usize = 101;
/// `intra_subpartitions_split_flag`: 1 context.
pub(crate) const INTRA_SUBPARTITIONS_SPLIT_FLAG: usize = 102;
/// `intra_luma_mpm_flag`: 1 context.
pub(crate) const INTRA_LUMA_MPM_FLAG: usize = 103;
/// `intra_luma_not_planar_flag`: 2 contexts.
pub(crate) const INTRA_LUMA_NOT_PLANAR_FLAG: usize = 104;
/// `cclm_mode_flag`: 1 context.
pub(crate) const CCLM_MODE_FLAG: usize = 106;
/// `cclm_mode_idx`: 1 context.
pub(crate) const CCLM_MODE_IDX: usize = 107;
/// `intra_chroma_pred_mode`: 1 context.
pub(crate) const INTRA_CHROMA_PRED_MODE: usize = 108;
/// `palette_transpose_flag`: 1 context.
pub(crate) const PALETTE_TRANSPOSE_FLAG: usize = 109;
/// `copy_above_palette_indices_flag`: 1 context.
pub(crate) const COPY_ABOVE_PALETTE_INDICES_FLAG: usize = 110;
/// `run_copy_flag`: 8 contexts.
pub(crate) const RUN_COPY_FLAG: usize = 111;
/// `cu_sbt_flag`: 2 contexts.
pub(crate) const CU_SBT_FLAG: usize = 119;
/// `cu_sbt_quad_flag`: 1 context.
pub(crate) const CU_SBT_QUAD_FLAG: usize = 121;
/// `cu_sbt_horizontal_flag`: 3 contexts.
pub(crate) const CU_SBT_HORIZONTAL_FLAG: usize = 122;
/// `cu_sbt_pos_flag`: 1 context.
pub(crate) const CU_SBT_POS_FLAG: usize = 125;
/// `lfnst_idx`: 3 contexts.
pub(crate) const LFNST_IDX: usize = 126;
/// `mts_idx`: 4 contexts.
pub(crate) const MTS_IDX: usize = 129;
/// `tu_y_coded_flag`: 4 contexts.
pub(crate) const TU_Y_CODED_FLAG: usize = 133;
/// `tu_cb_coded_flag`: 2 contexts.
pub(crate) const TU_CB_CODED_FLAG: usize = 137;
/// `tu_cr_coded_flag`: 3 contexts.
pub(crate) const TU_CR_CODED_FLAG: usize = 139;
/// `cu_qp_delta_abs`: 2 contexts.
pub(crate) const CU_QP_DELTA_ABS: usize = 142;
/// `cu_chroma_qp_offset_flag`: 1 context.
pub(crate) const CU_CHROMA_QP_OFFSET_FLAG: usize = 144;
/// `cu_chroma_qp_offset_idx`: 1 context.
pub(crate) const CU_CHROMA_QP_OFFSET_IDX: usize = 145;
/// `tu_joint_cbcr_residual_flag`: 3 contexts.
pub(crate) const TU_JOINT_CBCR_RESIDUAL_FLAG: usize = 146;
/// `transform_skip_flag`: 2 contexts.
pub(crate) const TRANSFORM_SKIP_FLAG: usize = 149;
/// `last_sig_coeff_x_prefix`: 23 contexts.
pub(crate) const LAST_SIG_COEFF_X_PREFIX: usize = 151;
/// `last_sig_coeff_y_prefix`: 23 contexts.
pub(crate) const LAST_SIG_COEFF_Y_PREFIX: usize = 174;
/// `sb_coded_flag`: 7 contexts.
pub(crate) const SB_CODED_FLAG: usize = 197;
/// `sig_coeff_flag`: 63 contexts.
pub(crate) const SIG_COEFF_FLAG: usize = 204;
/// `par_level_flag`: 33 contexts.
pub(crate) const PAR_LEVEL_FLAG: usize = 267;
/// `abs_level_gtx_flag`: 72 contexts.
pub(crate) const ABS_LEVEL_GTX_FLAG: usize = 300;
/// `coeff_sign_flag`: 6 contexts.
pub(crate) const COEFF_SIGN_FLAG: usize = 372;
/// Number of context variables.
pub(crate) const NUM_CTX: usize = 378;

/// `initValue` (9.3.2.2) per `initType`, in the order of the offsets above.
pub(crate) const INIT_VALUE: [[u8; NUM_CTX]; 3] = [
    [
        62, 39, 39, 54, 39, 39, 31, 39, 39, 46, 18, 30, 31, 18, 30, 31, 11, 11, 60, 13, 19, 28, 38,
        27, 29, 38, 20, 30, 31, 27, 6, 15, 25, 19, 37, 43, 42, 29, 27, 44, 36, 45, 36, 45, 35, 35,
        0, 26, 28, 17, 42, 36, 35, 35, 25, 26, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35,
        42, 35, 35, 35, 34, 35, 35, 6, 35, 35, 35, 35, 35, 35, 35, 35, 35, 35, 34, 14, 45, 52, 19,
        35, 1, 27, 33, 49, 50, 25, 25, 60, 33, 43, 45, 13, 28, 59, 27, 34, 42, 42, 50, 37, 45, 30,
        46, 45, 38, 46, 35, 35, 35, 35, 35, 35, 35, 28, 52, 42, 29, 0, 28, 0, 15, 12, 5, 7, 12, 21,
        33, 28, 36, 35, 35, 35, 35, 12, 21, 35, 25, 9, 13, 5, 4, 21, 14, 4, 6, 14, 21, 11, 14, 7,
        14, 5, 11, 21, 30, 22, 13, 42, 12, 4, 3, 13, 5, 4, 6, 13, 11, 14, 6, 5, 3, 14, 22, 6, 4, 3,
        6, 22, 29, 20, 34, 12, 4, 3, 18, 31, 25, 15, 18, 20, 38, 25, 19, 28, 14, 25, 20, 29, 30,
        19, 37, 30, 38, 11, 38, 46, 54, 27, 39, 39, 39, 44, 39, 39, 39, 18, 39, 39, 39, 27, 39, 39,
        39, 0, 39, 39, 39, 25, 27, 28, 37, 34, 53, 53, 46, 19, 46, 38, 39, 52, 39, 39, 39, 11, 39,
        39, 39, 19, 39, 39, 39, 25, 28, 38, 33, 25, 18, 26, 34, 27, 25, 26, 19, 42, 35, 33, 19, 27,
        35, 35, 34, 42, 20, 43, 20, 33, 25, 26, 42, 19, 27, 26, 50, 35, 20, 43, 11, 25, 25, 11, 27,
        20, 21, 33, 12, 28, 21, 22, 34, 28, 29, 29, 30, 36, 29, 45, 30, 23, 40, 33, 27, 28, 21, 37,
        36, 37, 45, 38, 46, 25, 1, 40, 25, 33, 11, 17, 25, 25, 18, 4, 17, 33, 26, 19, 13, 33, 19,
        20, 28, 22, 40, 9, 25, 18, 26, 35, 25, 26, 35, 28, 37, 11, 5, 5, 14, 10, 3, 3, 3, 12, 17,
        46, 28, 25, 46,
    ],
    [
        13, 23, 46, 4, 61, 54, 19, 46, 54, 46, 18, 21, 38, 18, 21, 38, 20, 12, 60, 5, 11, 35, 53,
        12, 6, 30, 13, 15, 31, 20, 14, 23, 18, 19, 6, 43, 35, 37, 34, 52, 43, 37, 21, 22, 25, 12,
        57, 59, 45, 0, 57, 44, 40, 35, 0, 21, 7, 6, 5, 12, 4, 40, 12, 13, 14, 35, 28, 20, 35, 34,
        59, 58, 60, 48, 60, 4, 5, 38, 7, 26, 43, 60, 57, 48, 57, 44, 5, 20, 44, 43, 46, 40, 36, 0,
        13, 41, 57, 58, 26, 25, 58, 33, 36, 36, 12, 20, 34, 27, 25, 42, 59, 51, 30, 30, 38, 23, 38,
        53, 46, 56, 57, 42, 20, 43, 12, 28, 37, 45, 27, 45, 40, 27, 0, 23, 5, 20, 7, 25, 28, 25,
        29, 45, 35, 35, 35, 35, 27, 36, 45, 25, 9, 6, 13, 12, 6, 6, 12, 14, 14, 13, 12, 29, 7, 6,
        13, 36, 28, 14, 13, 5, 26, 12, 4, 18, 5, 5, 12, 6, 6, 4, 6, 14, 5, 12, 14, 7, 13, 5, 13,
        21, 14, 20, 12, 34, 11, 4, 18, 25, 30, 25, 45, 18, 12, 29, 17, 41, 42, 29, 25, 49, 43, 37,
        33, 58, 51, 30, 19, 38, 38, 46, 34, 54, 54, 39, 6, 39, 39, 39, 19, 39, 54, 39, 19, 39, 39,
        39, 56, 39, 39, 39, 17, 34, 35, 21, 41, 59, 60, 38, 35, 45, 53, 54, 44, 39, 39, 39, 34, 38,
        62, 39, 26, 39, 39, 39, 40, 35, 44, 18, 17, 33, 18, 26, 42, 25, 33, 26, 42, 27, 25, 34, 42,
        42, 35, 26, 27, 42, 20, 20, 25, 25, 26, 11, 19, 27, 33, 42, 35, 35, 43, 3, 0, 17, 26, 19,
        35, 21, 25, 34, 20, 28, 29, 33, 27, 28, 29, 22, 34, 28, 44, 37, 38, 0, 25, 19, 20, 13, 14,
        57, 44, 30, 30, 23, 17, 0, 1, 17, 25, 18, 0, 9, 25, 33, 34, 9, 25, 18, 26, 20, 25, 18, 19,
        27, 29, 17, 9, 25, 10, 18, 4, 17, 33, 19, 20, 29, 18, 11, 4, 28, 2, 10, 3, 3, 5, 10, 53,
        43, 25, 46,
    ],
    [
        33, 52, 46, 25, 61, 54, 25, 61, 54, 46, 25, 35, 38, 25, 28, 38, 11, 26, 2, 2, 18, 27, 15,
        18, 28, 45, 26, 7, 23, 26, 36, 38, 18, 34, 21, 43, 42, 37, 42, 44, 28, 29, 28, 29, 25, 20,
        57, 60, 46, 0, 43, 45, 40, 35, 17, 6, 14, 13, 5, 4, 3, 40, 19, 13, 6, 35, 28, 5, 35, 34,
        59, 50, 38, 26, 60, 5, 12, 46, 15, 25, 43, 59, 57, 25, 58, 45, 4, 18, 51, 36, 46, 19, 21,
        0, 28, 56, 57, 50, 26, 25, 59, 33, 43, 44, 13, 6, 26, 27, 25, 35, 50, 58, 45, 45, 30, 38,
        45, 38, 46, 41, 57, 42, 35, 51, 27, 28, 52, 37, 27, 45, 25, 27, 0, 15, 6, 5, 14, 25, 37, 9,
        36, 45, 35, 35, 35, 35, 42, 43, 52, 25, 17, 6, 6, 12, 14, 6, 4, 14, 7, 6, 4, 29, 7, 6, 6,
        12, 28, 7, 13, 13, 35, 19, 5, 4, 5, 5, 20, 13, 13, 19, 21, 6, 12, 12, 14, 14, 5, 4, 12, 13,
        7, 13, 12, 41, 11, 5, 27, 25, 45, 25, 14, 18, 35, 45, 17, 41, 49, 36, 1, 49, 50, 37, 48,
        51, 58, 45, 26, 45, 53, 46, 49, 54, 61, 39, 35, 39, 39, 39, 19, 54, 39, 39, 50, 39, 39, 39,
        0, 39, 39, 39, 9, 49, 50, 36, 48, 59, 59, 38, 34, 45, 38, 31, 58, 39, 39, 39, 34, 38, 54,
        39, 41, 39, 39, 39, 25, 50, 37, 33, 40, 25, 41, 26, 42, 25, 33, 26, 34, 27, 25, 41, 42, 42,
        35, 33, 27, 35, 42, 43, 33, 25, 26, 34, 19, 27, 33, 42, 43, 35, 43, 11, 0, 0, 33, 34, 35,
        21, 25, 34, 35, 28, 29, 40, 42, 43, 29, 30, 49, 36, 37, 45, 38, 0, 40, 34, 43, 36, 37, 57,
        52, 45, 38, 46, 25, 0, 0, 17, 25, 26, 0, 9, 25, 33, 19, 0, 25, 33, 26, 20, 25, 33, 27, 35,
        22, 25, 1, 25, 33, 26, 12, 25, 33, 27, 28, 37, 19, 11, 4, 6, 3, 4, 4, 5, 35, 25, 46, 28,
        33, 38,
    ],
];
/// `shiftIdx` (9.3.2.2), in the order of the offsets above.
pub(crate) const SHIFT_IDX: [u8; NUM_CTX] = [
    0, 0, 0, 4, 0, 0, 1, 0, 0, 0, 4, 1, 4, 4, 1, 4, 0, 0, 0, 4, 12, 13, 8, 8, 13, 12, 5, 9, 9, 0,
    8, 8, 12, 12, 8, 9, 8, 9, 8, 5, 12, 13, 12, 13, 1, 0, 5, 4, 8, 1, 5, 8, 5, 1, 1, 4, 0, 0, 1, 4,
    4, 0, 4, 0, 0, 4, 5, 0, 4, 12, 0, 0, 4, 5, 0, 1, 4, 5, 5, 4, 10, 0, 1, 4, 4, 4, 0, 4, 9, 5, 1,
    1, 4, 1, 0, 9, 10, 9, 6, 5, 8, 9, 2, 6, 1, 5, 4, 9, 5, 5, 9, 9, 6, 9, 10, 5, 0, 9, 5, 1, 5, 10,
    8, 4, 1, 13, 9, 9, 10, 8, 0, 9, 0, 5, 1, 8, 9, 5, 0, 2, 1, 0, 8, 8, 8, 8, 1, 1, 0, 1, 1, 8, 5,
    4, 5, 4, 4, 5, 4, 1, 0, 4, 1, 0, 0, 0, 0, 1, 0, 0, 0, 5, 4, 4, 8, 5, 8, 5, 5, 4, 5, 5, 4, 0, 5,
    4, 1, 0, 0, 1, 4, 0, 0, 0, 6, 5, 5, 8, 5, 5, 8, 5, 8, 8, 12, 9, 9, 10, 9, 9, 9, 10, 8, 8, 8,
    10, 9, 13, 8, 8, 8, 8, 8, 5, 8, 0, 0, 0, 8, 8, 8, 8, 8, 0, 4, 4, 0, 0, 0, 0, 12, 12, 9, 13, 4,
    5, 8, 9, 8, 12, 12, 8, 4, 0, 0, 0, 8, 8, 8, 8, 4, 0, 0, 0, 13, 13, 8, 8, 9, 12, 13, 13, 13, 10,
    13, 13, 13, 13, 13, 13, 13, 13, 13, 10, 13, 13, 13, 13, 8, 12, 12, 12, 13, 13, 13, 13, 13, 13,
    13, 6, 9, 5, 10, 13, 13, 10, 9, 10, 13, 13, 13, 9, 10, 10, 10, 13, 8, 9, 10, 10, 13, 8, 8, 9,
    12, 12, 10, 5, 9, 9, 9, 13, 1, 5, 9, 9, 9, 6, 5, 9, 10, 10, 9, 9, 9, 9, 9, 9, 6, 8, 9, 9, 10,
    1, 5, 8, 8, 9, 6, 6, 9, 8, 8, 9, 4, 2, 1, 6, 1, 1, 1, 1, 1, 4, 4, 5, 8, 8,
];

/// Every syntax element with its first context and number of contexts, for the table test.
#[cfg(test)]
pub(crate) const ELEMENTS: &[(&str, usize, usize)] = &[
    ("alf_ctb_flag", ALF_CTB_FLAG, 9),
    ("alf_use_aps_flag", ALF_USE_APS_FLAG, 1),
    ("alf_ctb_cc_cb_idc", ALF_CTB_CC_CB_IDC, 3),
    ("alf_ctb_cc_cr_idc", ALF_CTB_CC_CR_IDC, 3),
    ("alf_ctb_filter_alt_idx", ALF_CTB_FILTER_ALT_IDX, 2),
    ("sao_merge_flag", SAO_MERGE_FLAG, 1),
    ("sao_type_idx", SAO_TYPE_IDX, 1),
    ("split_cu_flag", SPLIT_CU_FLAG, 9),
    ("split_qt_flag", SPLIT_QT_FLAG, 6),
    ("mtt_split_cu_vertical_flag", MTT_SPLIT_CU_VERTICAL_FLAG, 5),
    ("mtt_split_cu_binary_flag", MTT_SPLIT_CU_BINARY_FLAG, 4),
    ("non_inter_flag", NON_INTER_FLAG, 2),
    ("cu_skip_flag", CU_SKIP_FLAG, 3),
    ("pred_mode_ibc_flag", PRED_MODE_IBC_FLAG, 3),
    ("pred_mode_flag", PRED_MODE_FLAG, 2),
    ("pred_mode_plt_flag", PRED_MODE_PLT_FLAG, 1),
    ("general_merge_flag", GENERAL_MERGE_FLAG, 1),
    ("inter_pred_idc", INTER_PRED_IDC, 6),
    ("inter_affine_flag", INTER_AFFINE_FLAG, 3),
    ("cu_affine_type_flag", CU_AFFINE_TYPE_FLAG, 1),
    ("sym_mvd_flag", SYM_MVD_FLAG, 1),
    ("ref_idx", REF_IDX, 2),
    ("mvp_flag", MVP_FLAG, 1),
    ("amvr_flag", AMVR_FLAG, 2),
    ("amvr_precision_idx", AMVR_PRECISION_IDX, 3),
    ("bcw_idx", BCW_IDX, 1),
    ("cu_coded_flag", CU_CODED_FLAG, 1),
    ("regular_merge_flag", REGULAR_MERGE_FLAG, 2),
    ("mmvd_merge_flag", MMVD_MERGE_FLAG, 1),
    ("mmvd_cand_flag", MMVD_CAND_FLAG, 1),
    ("mmvd_distance_idx", MMVD_DISTANCE_IDX, 1),
    ("ciip_flag", CIIP_FLAG, 1),
    ("merge_subblock_flag", MERGE_SUBBLOCK_FLAG, 3),
    ("merge_subblock_idx", MERGE_SUBBLOCK_IDX, 1),
    ("merge_idx", MERGE_IDX, 1),
    ("abs_mvd_greater0_flag", ABS_MVD_GREATER0_FLAG, 1),
    ("abs_mvd_greater1_flag", ABS_MVD_GREATER1_FLAG, 1),
    ("cu_act_enabled_flag", CU_ACT_ENABLED_FLAG, 1),
    ("intra_bdpcm_luma_flag", INTRA_BDPCM_LUMA_FLAG, 1),
    ("intra_bdpcm_luma_dir_flag", INTRA_BDPCM_LUMA_DIR_FLAG, 1),
    ("intra_bdpcm_chroma_flag", INTRA_BDPCM_CHROMA_FLAG, 1),
    (
        "intra_bdpcm_chroma_dir_flag",
        INTRA_BDPCM_CHROMA_DIR_FLAG,
        1,
    ),
    ("intra_mip_flag", INTRA_MIP_FLAG, 4),
    ("intra_luma_ref_idx", INTRA_LUMA_REF_IDX, 2),
    (
        "intra_subpartitions_mode_flag",
        INTRA_SUBPARTITIONS_MODE_FLAG,
        1,
    ),
    (
        "intra_subpartitions_split_flag",
        INTRA_SUBPARTITIONS_SPLIT_FLAG,
        1,
    ),
    ("intra_luma_mpm_flag", INTRA_LUMA_MPM_FLAG, 1),
    ("intra_luma_not_planar_flag", INTRA_LUMA_NOT_PLANAR_FLAG, 2),
    ("cclm_mode_flag", CCLM_MODE_FLAG, 1),
    ("cclm_mode_idx", CCLM_MODE_IDX, 1),
    ("intra_chroma_pred_mode", INTRA_CHROMA_PRED_MODE, 1),
    ("palette_transpose_flag", PALETTE_TRANSPOSE_FLAG, 1),
    (
        "copy_above_palette_indices_flag",
        COPY_ABOVE_PALETTE_INDICES_FLAG,
        1,
    ),
    ("run_copy_flag", RUN_COPY_FLAG, 8),
    ("cu_sbt_flag", CU_SBT_FLAG, 2),
    ("cu_sbt_quad_flag", CU_SBT_QUAD_FLAG, 1),
    ("cu_sbt_horizontal_flag", CU_SBT_HORIZONTAL_FLAG, 3),
    ("cu_sbt_pos_flag", CU_SBT_POS_FLAG, 1),
    ("lfnst_idx", LFNST_IDX, 3),
    ("mts_idx", MTS_IDX, 4),
    ("tu_y_coded_flag", TU_Y_CODED_FLAG, 4),
    ("tu_cb_coded_flag", TU_CB_CODED_FLAG, 2),
    ("tu_cr_coded_flag", TU_CR_CODED_FLAG, 3),
    ("cu_qp_delta_abs", CU_QP_DELTA_ABS, 2),
    ("cu_chroma_qp_offset_flag", CU_CHROMA_QP_OFFSET_FLAG, 1),
    ("cu_chroma_qp_offset_idx", CU_CHROMA_QP_OFFSET_IDX, 1),
    (
        "tu_joint_cbcr_residual_flag",
        TU_JOINT_CBCR_RESIDUAL_FLAG,
        3,
    ),
    ("transform_skip_flag", TRANSFORM_SKIP_FLAG, 2),
    ("last_sig_coeff_x_prefix", LAST_SIG_COEFF_X_PREFIX, 23),
    ("last_sig_coeff_y_prefix", LAST_SIG_COEFF_Y_PREFIX, 23),
    ("sb_coded_flag", SB_CODED_FLAG, 7),
    ("sig_coeff_flag", SIG_COEFF_FLAG, 63),
    ("par_level_flag", PAR_LEVEL_FLAG, 33),
    ("abs_level_gtx_flag", ABS_LEVEL_GTX_FLAG, 72),
    ("coeff_sign_flag", COEFF_SIGN_FLAG, 6),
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
