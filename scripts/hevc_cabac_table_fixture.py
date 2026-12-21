#!/usr/bin/env python3
"""The H.265 CABAC tables of the reference decoder (HM) as a numbers-only test fixture (#1137).

usage: python3 -I scripts/hevc_cabac_table_fixture.py <HM>/source \\
           > crates/bitvue-hevc/tests/fixtures/hevc_cabac_tables.txt

Reads the initialisers of HM's context tables (Lib/TLibCommon/ContextTables.h), of the LPS range
table (Lib/TLibCommon/TComCABACTables.cpp) and of the state transition tables
(Lib/TLibCommon/ContextModel.cpp) as data (nothing of HM is run or copied), and writes them in the
standard's indexing:

    init <syntax element> <ctxInc> <initType> <initValue>    Tables 9-5 to 9-37; only the
                                                             initTypes that use the element
                                                             (Table 9-4)
    range_lps <pStateIdx> <qRangeIdx> <rangeTabLps>          Table 9-52
    trans_lps <pStateIdx> <transIdxLps>                      Table 9-53
    trans_mps <pStateIdx> <transIdxMps>                      Table 9-53

HM keeps one row per slice type in the order B, P, I; initType 0 is I, 1 is P (and B with
cabac_init_flag), 2 is B (and P with cabac_init_flag), so initType t is HM row 2 - t. MAP below
is the HM entry of each (element, ctxInc) (part_mode has one context in I slices and four in
P and B slices). Notes on HM's layout: its luma and chroma
significance contexts are two blocks of 28 and 16 whose last entry is the single context of
transform-skipped and bypass blocks (ctxInc 42 and 43, sigCtx 42 / 16 of 9.3.4.2.5); its
last-position contexts are 15 luma and 15 chroma of which chroma uses 3 (ctxInc 15..17); its
cbf contexts are 5 luma (cbf_luma uses 2) and 5 chroma; its mvd contexts are greater0 then
greater1; its cross-component contexts are 5 per chroma component, log2_res_scale_abs_plus1
bins 0..3 then res_scale_sign_flag. Its state tables are indexed by 2 * pStateIdx + valMps.
"""
import os
import re
import sys

src = sys.argv[1]


def read(*path):
    return open(os.path.join(src, *path), encoding="latin-1").read()


def numbers(text):
    text = re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.S)
    return [int(t) for t in re.findall(r"\b\d+\b", text)]


tables = read("Lib", "TLibCommon", "ContextTables.h")
macros = {m.group(1): m.group(2).split("//")[0] for m in re.finditer(r"#define\s+(\w+)\s+([^\n]*)", tables)}


def init_array(name):
    """HM's INIT_<name>: three rows (B, P, I) of numbers, CNU and macros expanded."""
    m = re.search(r"\b" + name + r"\s*\[[^\]]*\]\s*\[[^\]]*\]\s*=\s*\{(.*?)\};", tables, re.S)
    body = re.sub(r"//[^\n]*", "", m.group(1))
    for _ in range(3):
        body = re.sub(r"\b([A-Z][A-Z_0-9]+)\b", lambda k: macros.get(k.group(1), k.group(1)), body)
    rows = re.findall(r"\{([^{}]*)\}", body)
    assert len(rows) == 3, name
    return [numbers(r) for r in rows]


R = range
# element: (HM array, {ctxInc: HM index}, initTypes)
MAP = {
    "sao_merge_flag": ("INIT_SAO_MERGE_FLAG", {0: 0}, (0, 1, 2)),
    "sao_type_idx": ("INIT_SAO_TYPE_IDX", {0: 0}, (0, 1, 2)),
    "split_cu_flag": ("INIT_SPLIT_FLAG", {k: k for k in R(3)}, (0, 1, 2)),
    "cu_transquant_bypass_flag": ("INIT_CU_TRANSQUANT_BYPASS_FLAG", {0: 0}, (0, 1, 2)),
    "cu_skip_flag": ("INIT_SKIP_FLAG", {k: k for k in R(3)}, (1, 2)),
    "pred_mode_flag": ("INIT_PRED_MODE", {0: 0}, (1, 2)),
    "part_mode@0": ("INIT_PART_SIZE", {0: 0}, (0,)),
    "part_mode": ("INIT_PART_SIZE", {k: k for k in R(4)}, (1, 2)),
    "prev_intra_luma_pred_flag": ("INIT_INTRA_PRED_MODE", {0: 0}, (0, 1, 2)),
    "intra_chroma_pred_mode": ("INIT_CHROMA_PRED_MODE", {0: 0}, (0, 1, 2)),
    "rqt_root_cbf": ("INIT_QT_ROOT_CBF", {0: 0}, (1, 2)),
    "merge_flag": ("INIT_MERGE_FLAG_EXT", {0: 0}, (1, 2)),
    "merge_idx": ("INIT_MERGE_IDX_EXT", {0: 0}, (1, 2)),
    "inter_pred_idc": ("INIT_INTER_DIR", {k: k for k in R(5)}, (1, 2)),
    "ref_idx": ("INIT_REF_PIC", {k: k for k in R(2)}, (1, 2)),
    "mvp_flag": ("INIT_MVP_IDX", {0: 0}, (1, 2)),
    "split_transform_flag": ("INIT_TRANS_SUBDIV_FLAG", {k: k for k in R(3)}, (0, 1, 2)),
    "cbf_luma": ("INIT_QT_CBF", {k: k for k in R(2)}, (0, 1, 2)),
    "cbf_chroma": ("INIT_QT_CBF", {k: 5 + k for k in R(5)}, (0, 1, 2)),
    "abs_mvd_greater0_flag": ("INIT_MVD", {0: 0}, (1, 2)),
    "abs_mvd_greater1_flag": ("INIT_MVD", {0: 1}, (1, 2)),
    "cu_qp_delta_abs": ("INIT_DQP", {k: k for k in R(2)}, (0, 1, 2)),
    "transform_skip_flag": ("INIT_TRANSFORMSKIP_FLAG", {k: k for k in R(2)}, (0, 1, 2)),
    "last_sig_coeff_x_prefix": ("INIT_LAST", {k: k for k in R(18)}, (0, 1, 2)),
    "last_sig_coeff_y_prefix": ("INIT_LAST", {k: k for k in R(18)}, (0, 1, 2)),
    "coded_sub_block_flag": ("INIT_SIG_CG_FLAG", {k: k for k in R(4)}, (0, 1, 2)),
    "sig_coeff_flag": ("INIT_SIG_FLAG",
                       {**{k: k for k in R(27)}, **{k: k + 1 for k in R(27, 42)}, 42: 27, 43: 43},
                       (0, 1, 2)),
    "coeff_abs_level_greater1_flag": ("INIT_ONE_FLAG", {k: k for k in R(24)}, (0, 1, 2)),
    "coeff_abs_level_greater2_flag": ("INIT_ABS_FLAG", {k: k for k in R(6)}, (0, 1, 2)),
    "explicit_rdpcm_flag": ("INIT_EXPLICIT_RDPCM_FLAG", {k: k for k in R(2)}, (1, 2)),
    "explicit_rdpcm_dir_flag": ("INIT_EXPLICIT_RDPCM_DIR", {k: k for k in R(2)}, (1, 2)),
    "log2_res_scale_abs_plus1": ("INIT_CROSS_COMPONENT_PREDICTION",
                                 {4 * c + b: 5 * c + b for c in R(2) for b in R(4)}, (0, 1, 2)),
    "res_scale_sign_flag": ("INIT_CROSS_COMPONENT_PREDICTION", {c: 5 * c + 4 for c in R(2)}, (0, 1, 2)),
    "cu_chroma_qp_offset_flag": ("INIT_CHROMA_QP_ADJ_FLAG", {0: 0}, (0, 1, 2)),
    "cu_chroma_qp_offset_idx": ("INIT_CHROMA_QP_ADJ_IDC", {0: 0}, (0, 1, 2)),
}

print("# scripts/hevc_cabac_table_fixture.py <HM 20.0 source>: ContextTables.h, TComCABACTables.cpp, ContextModel.cpp")
for element, (array, entries, init_types) in MAP.items():
    rows = init_array(array)
    for t in init_types:
        for ctx_inc, k in sorted(entries.items()):
            print(f"init {element.split('@')[0]} {ctx_inc} {t} {rows[2 - t][k]}")

cabac = read("Lib", "TLibCommon", "TComCABACTables.cpp")
m = re.search(r"sm_aucLPSTable\[[^\]]*\]\[4\]\s*=\s*\{(.*?)\};", cabac, re.S)
lps = numbers(m.group(1))
assert len(lps) == 256
for s in range(64):
    for q in range(4):
        print(f"range_lps {s} {q} {lps[4 * s + q]}")

model = read("Lib", "TLibCommon", "ContextModel.cpp")


def state_table(name):
    m = re.search(name + r"\s*\[[^\]]*\]\s*=\s*\{(.*?)\};", model, re.S)
    t = numbers(m.group(1))
    assert len(t) == 128
    return t


nmps, nlps = state_table("m_aucNextStateMPS"), state_table("m_aucNextStateLPS")
for s in range(64):
    # valMps 0 and 1 give the same pStateIdx transition
    assert nmps[2 * s] >> 1 == nmps[2 * s + 1] >> 1 and nlps[2 * s] >> 1 == nlps[2 * s + 1] >> 1
    print(f"trans_lps {s} {nlps[2 * s] >> 1}")
    print(f"trans_mps {s} {nmps[2 * s] >> 1}")
