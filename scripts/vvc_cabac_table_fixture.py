#!/usr/bin/env python3
"""The H.266 CABAC context tables of the reference decoder (VTM) as a numbers-only test fixture
(#1137).

usage: python3 -I scripts/vvc_cabac_table_fixture.py <VTM>/source \\
           > crates/bitvue-vvc/tests/fixtures/vvc_cabac_tables.txt

Reads the initialisers of VTM's context sets (Lib/CommonLib/Contexts.cpp) as data (nothing of
VTM is run or copied) and writes them in the standard's indexing:

    init <syntax element> <ctxInc> <initType> <initValue>    Tables 51-127
    shift <syntax element> <ctxInc> <shiftIdx>

VTM keeps per context set one row per slice type in the order B, P, I and a fourth row of
shiftIdx; initType 0 is I, 1 is P (and B with sh_cabac_init_flag), 2 is B (and P with
sh_cabac_init_flag), so initType t is VTM row 2 - t. MAP below is the VTM entry of each
(element, ctxInc). Notes on VTM's layout: its sig_coeff_flag sets are indexed by channel type +
2 * max(0, QState - 1) (luma 12, chroma 8 contexts each), the standard's by QState set within a
channel type; its abs_level_gtx_flag sets GtxFlag[0..1] (luma, chroma) are the second flag
(abs_level_gtx_flag[n][1], greater than 3) and GtxFlag[2..3] the first (greater than 1); its
ImvFlag set holds amvr_flag (0, affine 2) and amvr_precision_idx (4, IBC 1, affine 3); its Mvd
set the two abs_mvd_greater flags; CcAlfFilterControlFlag Cb (0..2) then Cr (3..5); BDPCMMode
the luma flag, luma direction, chroma flag, chroma direction; ISPMode the mode flag and the
split flag; IdxRunModel and CopyRunModel the run_copy_flag contexts of an index run (0..4)
and a copy-above run (5..7).
"""
import os
import re
import sys

src = sys.argv[1]
text = open(os.path.join(src, "Lib", "CommonLib", "Contexts.cpp"), encoding="latin-1").read()
text = re.sub(r"//[^\n]*", "", text)
macros = {"CNU": "35", "DWS": "8", "DWE": "18"}


def rows(body):
    for k, v in macros.items():
        body = re.sub(r"\b" + k + r"\b", v, body)
    out = [[int(t) for t in re.findall(r"\d+", r)] for r in re.findall(r"\{([^{}]*)\}", body)]
    assert len(out) == 4, body
    return out


sets = {}
for m in re.finditer(r"const CtxSet ContextSetCfg::(\w+)(\[\])?\s*=\s*(.*?);\n", text, re.S):
    name, array, body = m.group(1), m.group(2), m.group(3)
    if "addCtxSet" not in body:
        continue  # a union of other sets
    if array:
        for i, part in enumerate(body.split("addCtxSet")[1:]):
            sets[f"{name}[{i}]"] = rows(part)
    else:
        sets[name] = rows(body)


def run(set_name, n, first=0):
    return [(set_name, first + k) for k in range(n)]


R = range
# element: [(VTM set, index) per ctxInc]
MAP = {
    "alf_ctb_flag": run("alfCtbFlag", 9),
    "alf_use_aps_flag": run("alfUseApsFlag", 1),
    "alf_ctb_cc_cb_idc": run("CcAlfFilterControlFlag", 3),
    "alf_ctb_cc_cr_idc": run("CcAlfFilterControlFlag", 3, 3),
    "alf_ctb_filter_alt_idx": run("ctbAlfAlternative", 2),
    "sao_merge_flag": run("SaoMergeFlag", 1),
    "sao_type_idx": run("SaoTypeIdx", 1),
    "split_cu_flag": run("SplitFlag", 9),
    "split_qt_flag": run("SplitQtFlag", 6),
    "mtt_split_cu_vertical_flag": run("SplitHvFlag", 5),
    "mtt_split_cu_binary_flag": run("Split12Flag", 4),
    "non_inter_flag": run("ModeConsFlag", 2),
    "cu_skip_flag": run("SkipFlag", 3),
    "pred_mode_ibc_flag": run("IBCFlag", 3),
    "pred_mode_flag": run("PredMode", 2),
    "pred_mode_plt_flag": run("PLTFlag", 1),
    "general_merge_flag": run("MergeFlag", 1),
    "inter_pred_idc": run("InterDir", 6),
    "inter_affine_flag": run("AffineFlag", 3),
    "cu_affine_type_flag": run("AffineType", 1),
    "sym_mvd_flag": run("SmvdFlag", 1),
    "ref_idx": run("RefPic", 2),
    "mvp_flag": run("MVPIdx", 1),
    "amvr_flag": [("ImvFlag", 0), ("ImvFlag", 2)],
    "amvr_precision_idx": [("ImvFlag", 4), ("ImvFlag", 1), ("ImvFlag", 3)],
    "bcw_idx": run("bcwIdx", 1),
    "cu_coded_flag": run("QtRootCbf", 1),
    "regular_merge_flag": run("RegularMergeFlag", 2),
    "mmvd_merge_flag": run("MmvdFlag", 1),
    "mmvd_cand_flag": run("MmvdMergeIdx", 1),
    "mmvd_distance_idx": run("MmvdStepMvpIdx", 1),
    "ciip_flag": run("CiipFlag", 1),
    "merge_subblock_flag": run("SubblockMergeFlag", 3),
    "merge_subblock_idx": run("AffMergeIdx", 1),
    "merge_idx": run("MergeIdx", 1),
    "abs_mvd_greater0_flag": run("Mvd", 1),
    "abs_mvd_greater1_flag": run("Mvd", 1, 1),
    "cu_act_enabled_flag": run("ACTFlag", 1),
    "intra_bdpcm_luma_flag": run("BDPCMMode", 1),
    "intra_bdpcm_luma_dir_flag": run("BDPCMMode", 1, 1),
    "intra_bdpcm_chroma_flag": run("BDPCMMode", 1, 2),
    "intra_bdpcm_chroma_dir_flag": run("BDPCMMode", 1, 3),
    "intra_mip_flag": run("MipFlag", 4),
    "intra_luma_ref_idx": run("MultiRefLineIdx", 2),
    "intra_subpartitions_mode_flag": run("ISPMode", 1),
    "intra_subpartitions_split_flag": run("ISPMode", 1, 1),
    "intra_luma_mpm_flag": run("IntraLumaMpmFlag", 1),
    "intra_luma_not_planar_flag": run("IntraLumaPlanarFlag", 2),
    "cclm_mode_flag": run("CclmModeFlag", 1),
    "cclm_mode_idx": run("CclmModeIdx", 1),
    "intra_chroma_pred_mode": run("IntraChromaPredMode", 1),
    "palette_transpose_flag": run("RotationFlag", 1),
    "copy_above_palette_indices_flag": run("RunTypeFlag", 1),
    "run_copy_flag": run("IdxRunModel", 5) + run("CopyRunModel", 3),
    "cu_sbt_flag": run("SbtFlag", 2),
    "cu_sbt_quad_flag": run("SbtQuadFlag", 1),
    "cu_sbt_horizontal_flag": run("SbtHorFlag", 3),
    "cu_sbt_pos_flag": run("SbtPosFlag", 1),
    "lfnst_idx": run("LFNSTIdx", 3),
    "mts_idx": run("MTSIdx", 4),
    "tu_y_coded_flag": run("QtCbf[0]", 4),
    "tu_cb_coded_flag": run("QtCbf[1]", 2),
    "tu_cr_coded_flag": run("QtCbf[2]", 3),
    "cu_qp_delta_abs": run("DeltaQP", 2),
    "cu_chroma_qp_offset_flag": run("ChromaQpAdjFlag", 1),
    "cu_chroma_qp_offset_idx": run("ChromaQpAdjIdc", 1),
    "tu_joint_cbcr_residual_flag": run("JointCbCrFlag", 3),
    "transform_skip_flag": run("TransformSkipFlag", 2),
    "last_sig_coeff_x_prefix": run("LastX[0]", 20) + run("LastX[1]", 3),
    "last_sig_coeff_y_prefix": run("LastY[0]", 20) + run("LastY[1]", 3),
    "sb_coded_flag": run("SigCoeffGroup[0]", 2) + run("SigCoeffGroup[1]", 2) + run("TsSigCoeffGroup", 3),
    "sig_coeff_flag": [e for s in R(3) for e in run(f"SigFlag[{2 * s}]", 12)]
    + [e for s in R(3) for e in run(f"SigFlag[{2 * s + 1}]", 8)]
    + run("TsSigFlag", 3),
    "par_level_flag": run("ParFlag[0]", 21) + run("ParFlag[1]", 11) + run("TsParFlag", 1),
    "abs_level_gtx_flag": run("GtxFlag[2]", 21) + run("GtxFlag[3]", 11) + run("GtxFlag[0]", 21)
    + run("GtxFlag[1]", 11) + run("TsLrg1Flag", 4) + run("TsGtxFlag", 4, 1),
    "coeff_sign_flag": run("TsResidualSign", 6),
}

used = set()
print("# scripts/vvc_cabac_table_fixture.py <VTM 24.0 source>: Contexts.cpp")
for element, entries in MAP.items():
    for ctx_inc, (s, k) in enumerate(entries):
        used.add((s, k))
        for t in R(3):
            print(f"init {element} {ctx_inc} {t} {sets[s][2 - t][k]}")
        print(f"shift {element} {ctx_inc} {sets[s][3][k]}")
# Every VTM context is some element's, but TsGtxFlag 0 (VTM indexes that set by the threshold
# / 2 of the flags greater than 3, 5, 7 and 9: 1..4).
missing = [(s, k) for s, r in sets.items() for k in R(len(r[0])) if (s, k) not in used | {("TsGtxFlag", 0)}]
assert not missing, missing
