//! The context variables of slice_segment_data() (H.265 9.3.2.2): their layout, one block of
//! ctxInc per syntax element in the order of Table 9-4, and their initValue by initType
//! (Tables 9-5 to 9-37).
//!
//! `INIT_VALUE` was generated from `tests/fixtures/hevc_cabac_tables.txt`
//! (`scripts/hevc_cabac_table_fixture.py`, the reference decoder's tables in the standard's
//! indexing), and `cabac_table_tests` compares it with that fixture entry by entry. 0 marks a
//! context an initType does not use (no initValue is 0).

/// (pStateIdx, valMps).
pub(super) type Ctx = (u8, u8);

pub(super) const SAO_MERGE: usize = 0;
pub(super) const SAO_TYPE: usize = 1;
pub(super) const SPLIT_CU: usize = 2;
pub(super) const TRANSQUANT_BYPASS: usize = 5;
pub(super) const CU_SKIP: usize = 6;
pub(super) const PRED_MODE: usize = 9;
pub(super) const PART_MODE: usize = 10;
pub(super) const PREV_INTRA_LUMA: usize = 14;
pub(super) const INTRA_CHROMA: usize = 15;
pub(super) const RQT_ROOT_CBF: usize = 16;
pub(super) const MERGE_FLAG: usize = 17;
pub(super) const MERGE_IDX: usize = 18;
pub(super) const INTER_PRED_IDC: usize = 19;
pub(super) const REF_IDX: usize = 24;
pub(super) const MVP_FLAG: usize = 26;
pub(super) const SPLIT_TRANSFORM: usize = 27;
pub(super) const CBF_LUMA: usize = 30;
pub(super) const CBF_CHROMA: usize = 32;
pub(super) const MVD_GREATER0: usize = 37;
pub(super) const MVD_GREATER1: usize = 38;
pub(super) const CU_QP_DELTA_ABS: usize = 39;
pub(super) const TRANSFORM_SKIP: usize = 41;
pub(super) const LAST_X_PREFIX: usize = 43;
pub(super) const LAST_Y_PREFIX: usize = 61;
pub(super) const CODED_SUB_BLOCK: usize = 79;
pub(super) const SIG_COEFF: usize = 83;
pub(super) const GREATER1: usize = 127;
pub(super) const GREATER2: usize = 151;
pub(super) const EXPLICIT_RDPCM: usize = 157;
pub(super) const EXPLICIT_RDPCM_DIR: usize = 159;
pub(super) const RES_SCALE_ABS: usize = 161;
pub(super) const RES_SCALE_SIGN: usize = 169;
pub(super) const CHROMA_QP_OFFSET_FLAG: usize = 171;
pub(super) const CHROMA_QP_OFFSET_IDX: usize = 172;
/// Number of context variables.
pub(super) const NUM_CTX: usize = 173;
/// initValue of each context variable for initType 0, 1, 2; 0 where the initType has none.
#[rustfmt::skip]
pub(super) static INIT_VALUE: [[u8; 3]; NUM_CTX] = [
    [153, 153, 153], // sao_merge_flag 0
    [200, 185, 160], // sao_type_idx 0
    [139, 107, 107], // split_cu_flag 0
    [141, 139, 139], // split_cu_flag 1
    [157, 126, 126], // split_cu_flag 2
    [154, 154, 154], // cu_transquant_bypass_flag 0
    [  0, 197, 197], // cu_skip_flag 0
    [  0, 185, 185], // cu_skip_flag 1
    [  0, 201, 201], // cu_skip_flag 2
    [  0, 149, 134], // pred_mode_flag 0
    [184, 154, 154], // part_mode 0
    [  0, 139, 139], // part_mode 1
    [  0, 154, 154], // part_mode 2
    [  0, 154, 154], // part_mode 3
    [184, 154, 183], // prev_intra_luma_pred_flag 0
    [ 63, 152, 152], // intra_chroma_pred_mode 0
    [  0,  79,  79], // rqt_root_cbf 0
    [  0, 110, 154], // merge_flag 0
    [  0, 122, 137], // merge_idx 0
    [  0,  95,  95], // inter_pred_idc 0
    [  0,  79,  79], // inter_pred_idc 1
    [  0,  63,  63], // inter_pred_idc 2
    [  0,  31,  31], // inter_pred_idc 3
    [  0,  31,  31], // inter_pred_idc 4
    [  0, 153, 153], // ref_idx 0
    [  0, 153, 153], // ref_idx 1
    [  0, 168, 168], // mvp_flag 0
    [153, 124, 224], // split_transform_flag 0
    [138, 138, 167], // split_transform_flag 1
    [138,  94, 122], // split_transform_flag 2
    [111, 153, 153], // cbf_luma 0
    [141, 111, 111], // cbf_luma 1
    [ 94, 149, 149], // cbf_chroma 0
    [138, 107,  92], // cbf_chroma 1
    [182, 167, 167], // cbf_chroma 2
    [154, 154, 154], // cbf_chroma 3
    [154, 154, 154], // cbf_chroma 4
    [  0, 140, 169], // abs_mvd_greater0_flag 0
    [  0, 198, 198], // abs_mvd_greater1_flag 0
    [154, 154, 154], // cu_qp_delta_abs 0
    [154, 154, 154], // cu_qp_delta_abs 1
    [139, 139, 139], // transform_skip_flag 0
    [139, 139, 139], // transform_skip_flag 1
    [110, 125, 125], // last_sig_coeff_x_prefix 0
    [110, 110, 110], // last_sig_coeff_x_prefix 1
    [124,  94, 124], // last_sig_coeff_x_prefix 2
    [125, 110, 110], // last_sig_coeff_x_prefix 3
    [140,  95,  95], // last_sig_coeff_x_prefix 4
    [153,  79,  94], // last_sig_coeff_x_prefix 5
    [125, 125, 125], // last_sig_coeff_x_prefix 6
    [127, 111, 111], // last_sig_coeff_x_prefix 7
    [140, 110, 111], // last_sig_coeff_x_prefix 8
    [109,  78,  79], // last_sig_coeff_x_prefix 9
    [111, 110, 125], // last_sig_coeff_x_prefix 10
    [143, 111, 126], // last_sig_coeff_x_prefix 11
    [127, 111, 111], // last_sig_coeff_x_prefix 12
    [111,  95, 111], // last_sig_coeff_x_prefix 13
    [ 79,  94,  79], // last_sig_coeff_x_prefix 14
    [108, 108, 108], // last_sig_coeff_x_prefix 15
    [123, 123, 123], // last_sig_coeff_x_prefix 16
    [ 63, 108,  93], // last_sig_coeff_x_prefix 17
    [110, 125, 125], // last_sig_coeff_y_prefix 0
    [110, 110, 110], // last_sig_coeff_y_prefix 1
    [124,  94, 124], // last_sig_coeff_y_prefix 2
    [125, 110, 110], // last_sig_coeff_y_prefix 3
    [140,  95,  95], // last_sig_coeff_y_prefix 4
    [153,  79,  94], // last_sig_coeff_y_prefix 5
    [125, 125, 125], // last_sig_coeff_y_prefix 6
    [127, 111, 111], // last_sig_coeff_y_prefix 7
    [140, 110, 111], // last_sig_coeff_y_prefix 8
    [109,  78,  79], // last_sig_coeff_y_prefix 9
    [111, 110, 125], // last_sig_coeff_y_prefix 10
    [143, 111, 126], // last_sig_coeff_y_prefix 11
    [127, 111, 111], // last_sig_coeff_y_prefix 12
    [111,  95, 111], // last_sig_coeff_y_prefix 13
    [ 79,  94,  79], // last_sig_coeff_y_prefix 14
    [108, 108, 108], // last_sig_coeff_y_prefix 15
    [123, 123, 123], // last_sig_coeff_y_prefix 16
    [ 63, 108,  93], // last_sig_coeff_y_prefix 17
    [ 91, 121, 121], // coded_sub_block_flag 0
    [171, 140, 140], // coded_sub_block_flag 1
    [134,  61,  61], // coded_sub_block_flag 2
    [141, 154, 154], // coded_sub_block_flag 3
    [111, 155, 170], // sig_coeff_flag 0
    [111, 154, 154], // sig_coeff_flag 1
    [125, 139, 139], // sig_coeff_flag 2
    [110, 153, 153], // sig_coeff_flag 3
    [110, 139, 139], // sig_coeff_flag 4
    [ 94, 123, 123], // sig_coeff_flag 5
    [124, 123, 123], // sig_coeff_flag 6
    [108,  63,  63], // sig_coeff_flag 7
    [124, 153, 124], // sig_coeff_flag 8
    [107, 166, 166], // sig_coeff_flag 9
    [125, 183, 183], // sig_coeff_flag 10
    [141, 140, 140], // sig_coeff_flag 11
    [179, 136, 136], // sig_coeff_flag 12
    [153, 153, 153], // sig_coeff_flag 13
    [125, 154, 154], // sig_coeff_flag 14
    [107, 166, 166], // sig_coeff_flag 15
    [125, 183, 183], // sig_coeff_flag 16
    [141, 140, 140], // sig_coeff_flag 17
    [179, 136, 136], // sig_coeff_flag 18
    [153, 153, 153], // sig_coeff_flag 19
    [125, 154, 154], // sig_coeff_flag 20
    [107, 166, 166], // sig_coeff_flag 21
    [125, 183, 183], // sig_coeff_flag 22
    [141, 140, 140], // sig_coeff_flag 23
    [179, 136, 136], // sig_coeff_flag 24
    [153, 153, 153], // sig_coeff_flag 25
    [125, 154, 154], // sig_coeff_flag 26
    [140, 170, 170], // sig_coeff_flag 27
    [139, 153, 153], // sig_coeff_flag 28
    [182, 123, 138], // sig_coeff_flag 29
    [182, 123, 138], // sig_coeff_flag 30
    [152, 107, 122], // sig_coeff_flag 31
    [136, 121, 121], // sig_coeff_flag 32
    [152, 107, 122], // sig_coeff_flag 33
    [136, 121, 121], // sig_coeff_flag 34
    [153, 167, 167], // sig_coeff_flag 35
    [136, 151, 151], // sig_coeff_flag 36
    [139, 183, 183], // sig_coeff_flag 37
    [111, 140, 140], // sig_coeff_flag 38
    [136, 151, 151], // sig_coeff_flag 39
    [139, 183, 183], // sig_coeff_flag 40
    [111, 140, 140], // sig_coeff_flag 41
    [141, 140, 140], // sig_coeff_flag 42
    [111, 140, 140], // sig_coeff_flag 43
    [140, 154, 154], // coeff_abs_level_greater1_flag 0
    [ 92, 196, 196], // coeff_abs_level_greater1_flag 1
    [137, 196, 167], // coeff_abs_level_greater1_flag 2
    [138, 167, 167], // coeff_abs_level_greater1_flag 3
    [140, 154, 154], // coeff_abs_level_greater1_flag 4
    [152, 152, 152], // coeff_abs_level_greater1_flag 5
    [138, 167, 167], // coeff_abs_level_greater1_flag 6
    [139, 182, 182], // coeff_abs_level_greater1_flag 7
    [153, 182, 182], // coeff_abs_level_greater1_flag 8
    [ 74, 134, 134], // coeff_abs_level_greater1_flag 9
    [149, 149, 149], // coeff_abs_level_greater1_flag 10
    [ 92, 136, 136], // coeff_abs_level_greater1_flag 11
    [139, 153, 153], // coeff_abs_level_greater1_flag 12
    [107, 121, 121], // coeff_abs_level_greater1_flag 13
    [122, 136, 136], // coeff_abs_level_greater1_flag 14
    [152, 137, 122], // coeff_abs_level_greater1_flag 15
    [140, 169, 169], // coeff_abs_level_greater1_flag 16
    [179, 194, 208], // coeff_abs_level_greater1_flag 17
    [166, 166, 166], // coeff_abs_level_greater1_flag 18
    [182, 167, 167], // coeff_abs_level_greater1_flag 19
    [140, 154, 154], // coeff_abs_level_greater1_flag 20
    [227, 167, 152], // coeff_abs_level_greater1_flag 21
    [122, 137, 167], // coeff_abs_level_greater1_flag 22
    [197, 182, 182], // coeff_abs_level_greater1_flag 23
    [138, 107, 107], // coeff_abs_level_greater2_flag 0
    [153, 167, 167], // coeff_abs_level_greater2_flag 1
    [136,  91,  91], // coeff_abs_level_greater2_flag 2
    [167, 122, 107], // coeff_abs_level_greater2_flag 3
    [152, 107, 107], // coeff_abs_level_greater2_flag 4
    [152, 167, 167], // coeff_abs_level_greater2_flag 5
    [  0, 139, 139], // explicit_rdpcm_flag 0
    [  0, 139, 139], // explicit_rdpcm_flag 1
    [  0, 139, 139], // explicit_rdpcm_dir_flag 0
    [  0, 139, 139], // explicit_rdpcm_dir_flag 1
    [154, 154, 154], // log2_res_scale_abs_plus1 0
    [154, 154, 154], // log2_res_scale_abs_plus1 1
    [154, 154, 154], // log2_res_scale_abs_plus1 2
    [154, 154, 154], // log2_res_scale_abs_plus1 3
    [154, 154, 154], // log2_res_scale_abs_plus1 4
    [154, 154, 154], // log2_res_scale_abs_plus1 5
    [154, 154, 154], // log2_res_scale_abs_plus1 6
    [154, 154, 154], // log2_res_scale_abs_plus1 7
    [154, 154, 154], // res_scale_sign_flag 0
    [154, 154, 154], // res_scale_sign_flag 1
    [154, 154, 154], // cu_chroma_qp_offset_flag 0
    [154, 154, 154], // cu_chroma_qp_offset_idx 0
];
/// (syntax element, first context, number of contexts) in layout order.
#[cfg(test)]
pub(super) static ELEMENTS: [(&str, usize, usize); 34] = [
    ("sao_merge_flag", SAO_MERGE, 1),
    ("sao_type_idx", SAO_TYPE, 1),
    ("split_cu_flag", SPLIT_CU, 3),
    ("cu_transquant_bypass_flag", TRANSQUANT_BYPASS, 1),
    ("cu_skip_flag", CU_SKIP, 3),
    ("pred_mode_flag", PRED_MODE, 1),
    ("part_mode", PART_MODE, 4),
    ("prev_intra_luma_pred_flag", PREV_INTRA_LUMA, 1),
    ("intra_chroma_pred_mode", INTRA_CHROMA, 1),
    ("rqt_root_cbf", RQT_ROOT_CBF, 1),
    ("merge_flag", MERGE_FLAG, 1),
    ("merge_idx", MERGE_IDX, 1),
    ("inter_pred_idc", INTER_PRED_IDC, 5),
    ("ref_idx", REF_IDX, 2),
    ("mvp_flag", MVP_FLAG, 1),
    ("split_transform_flag", SPLIT_TRANSFORM, 3),
    ("cbf_luma", CBF_LUMA, 2),
    ("cbf_chroma", CBF_CHROMA, 5),
    ("abs_mvd_greater0_flag", MVD_GREATER0, 1),
    ("abs_mvd_greater1_flag", MVD_GREATER1, 1),
    ("cu_qp_delta_abs", CU_QP_DELTA_ABS, 2),
    ("transform_skip_flag", TRANSFORM_SKIP, 2),
    ("last_sig_coeff_x_prefix", LAST_X_PREFIX, 18),
    ("last_sig_coeff_y_prefix", LAST_Y_PREFIX, 18),
    ("coded_sub_block_flag", CODED_SUB_BLOCK, 4),
    ("sig_coeff_flag", SIG_COEFF, 44),
    ("coeff_abs_level_greater1_flag", GREATER1, 24),
    ("coeff_abs_level_greater2_flag", GREATER2, 6),
    ("explicit_rdpcm_flag", EXPLICIT_RDPCM, 2),
    ("explicit_rdpcm_dir_flag", EXPLICIT_RDPCM_DIR, 2),
    ("log2_res_scale_abs_plus1", RES_SCALE_ABS, 8),
    ("res_scale_sign_flag", RES_SCALE_SIGN, 2),
    ("cu_chroma_qp_offset_flag", CHROMA_QP_OFFSET_FLAG, 1),
    ("cu_chroma_qp_offset_idx", CHROMA_QP_OFFSET_IDX, 1),
];

/// The context variables of a slice segment, and the initType they were initialized with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Contexts {
    pub(super) s: [Ctx; NUM_CTX],
    pub(super) init_type: u8,
}

/// Context initialization (9.3.2.2, 9-6).
pub(super) fn init_ctx(init_value: u8, slice_qp: i32) -> Ctx {
    let m = 5 * i32::from(init_value >> 4) - 45;
    let n = (i32::from(init_value & 15) << 3) - 16;
    let pre = (((m * slice_qp.clamp(0, 51)) >> 4) + n).clamp(1, 126);
    if pre <= 63 {
        ((63 - pre) as u8, 0)
    } else {
        ((pre - 64) as u8, 1)
    }
}

impl Contexts {
    /// Every context variable initialized for `init_type` at SliceQpY `qp`; those the initType
    /// does not use as for initValue 154.
    pub(super) fn new(init_type: usize, qp: i32) -> Self {
        let mut s = [(0, 0); NUM_CTX];
        for (c, v) in s.iter_mut().zip(INIT_VALUE.iter()) {
            let init = match v[init_type] {
                0 => 154,
                x => x,
            };
            *c = init_ctx(init, qp);
        }
        Contexts {
            s,
            init_type: init_type as u8,
        }
    }
}

/// The syntax element and ctxInc of context variable `idx`.
#[cfg(test)]
pub(super) fn element_of(idx: usize) -> (&'static str, usize) {
    ELEMENTS
        .iter()
        .find(|(_, first, n)| (*first..first + n).contains(&idx))
        .map_or(("?", idx), |(name, first, _)| (*name, idx - first))
}

#[cfg(test)]
thread_local! {
    /// The (context variable, initType) pairs decoded on this thread while recording.
    static COVERAGE: std::cell::RefCell<Option<std::collections::BTreeSet<(usize, u8)>>> =
        const { std::cell::RefCell::new(None) };
}

/// Note a decoded bin of context variable `idx` with `init_type` (tests only).
#[inline]
pub(super) fn record(idx: usize, init_type: u8) {
    #[cfg(test)]
    COVERAGE.with(|c| {
        if let Some(set) = c.borrow_mut().as_mut() {
            set.insert((idx, init_type));
        }
    });
    #[cfg(not(test))]
    let _ = (idx, init_type);
}

/// Run `f` and return the (context variable, initType) pairs it decoded.
#[cfg(test)]
pub(super) fn recording<T>(f: impl FnOnce() -> T) -> (T, std::collections::BTreeSet<(usize, u8)>) {
    COVERAGE.with(|c| *c.borrow_mut() = Some(Default::default()));
    let out = f();
    let set = COVERAGE.with(|c| c.borrow_mut().take().unwrap_or_default());
    (out, set)
}
