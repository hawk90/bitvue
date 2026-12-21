#!/usr/bin/env python3
"""The H.264 CABAC tables of the reference decoder (JM) as a numbers-only test fixture (#1022).

usage: python3 -I scripts/avc_cabac_table_fixture.py <JM>/source \\
           > crates/bitvue-avc/tests/fixtures/avc_cabac_tables.txt

Reads the initialisers of JM's context tables (lib/lcommon/ctx_tables.h), of rLPS_table_64x4 and
the state transition tables (app/ldecod/biaridecod.h) and of the 8x8 significance / last maps
(app/ldecod/cabac.c) as data (nothing of JM is run or copied), and writes them in the standard's
indexing:

    init <ctxIdx> <I|0|1|2> <m> <n>      Tables 9-12 to 9-33: (m, n) of ctxIdx for I and SI slices
                                         (I) or cabac_init_idc 0..2; only the ctxIdx the slice type
                                         uses (Table 9-34), so none for 0..10 with 0..2, 11..59 with
                                         I, or 276 (end_of_slice_flag, no context)
    range_lps <pStateIdx> <qCodIRangeIdx> <codIRangeLPS>     Table 9-44
    trans_lps <pStateIdx> <transIdxLPS>                       Table 9-45
    trans_mps <pStateIdx> <transIdxMPS>                       Table 9-45
    sig8x8_frame <levelListIdx> <ctxIdxInc>                   Table 9-43, frame coded
    sig8x8_field <levelListIdx> <ctxIdxInc>                   Table 9-43, field coded
    last8x8 <levelListIdx> <ctxIdxInc>                        Table 9-43

JM keeps its contexts by syntax element and block type, not by ctxIdx; MAP below is the ctxIdx of
each of JM's entries (Table 9-34 offsets, ctxBlockCatOffset of Table 9-40). Notes on JM's layout:
its significance and last contexts of AC blocks (ctxBlockCat 1, 4, 7, 11) are indexed by the scan
position, which is levelListIdx + 1; its coeff_abs_level_minus1 contexts are split into the first
bin (ONE, ctxIdxInc 0..4) and the others (ABS, ctxIdxInc 5..9); its mvd bin 0 contexts sit at 0, 2
and 3 of a row of five; and the mb_type suffix of an I macroblock in a B slice (ctxIdx 33..35) uses
the P slice row (ctxIdx 18..20), whose (m, n) are the same.
"""
import os, re, sys

src = sys.argv[1]


def read(*path):
    return open(os.path.join(src, *path), encoding="latin-1").read()


def nested(text):
    """A C brace initialiser as nested lists of ints."""
    text = re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.S)
    text = text.replace("CTX_UNUSED", "{0,64}").replace("CTX_UNDEF", "{0,63}")
    stack = [[]]
    for t in re.findall(r"[{}]|-?\d+", text):
        if t == "{":
            stack.append([])
        elif t == "}":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(int(t))
    return stack[0][0]


def array(text, name):
    m = re.search(r"\b" + name + r"\s*(?:\[[^\]]*\])+\s*=\s*", text)
    start = m.end()
    end = text.index("};", start)
    return nested(text[start:end + 1])


ctx = read("lib", "lcommon", "ctx_tables.h")
TABLES = {}
for name in ["MB_TYPE", "B8_TYPE", "MV_RES", "REF_NO", "TRANSFORM_SIZE", "DELTA_QP", "MB_AFF",
             "IPR", "CIPR", "CBP", "BCBP", "MAP", "LAST", "ONE", "ABS", "FLD_MAP", "FLD_LAST"]:
    TABLES[name] = {"I": array(ctx, f"INIT_{name}_I"), "P": array(ctx, f"INIT_{name}_P")}

# ctxIdx -> (JM table, row, column), and which slice classes use it.
MAP = {}


def put(first, table, row, cols, classes):
    for k, col in enumerate(cols):
        MAP[first + k] = (table, row, col, classes)


IP = "I0"  # I and P/B
put(0, "MB_TYPE", 1, range(3), "I")                    # mb_type SI prefix
put(3, "MB_TYPE", 0, [0, 1, 2, 4, 5, 6, 7, 8], "I")    # mb_type I
put(11, "MB_TYPE", 1, range(3), "P")                   # mb_skip_flag P/SP
put(14, "MB_TYPE", 1, [4, 5, 6, 7, 8, 9, 10], "P")     # mb_type P/SP prefix 14..16, suffix 17..20
put(21, "B8_TYPE", 0, [1, 3, 4], "P")                  # sub_mb_type P/SP
put(24, "MB_TYPE", 2, [7, 8, 9], "P")                  # mb_skip_flag B
put(27, "MB_TYPE", 2, [0, 1, 2, 4, 5, 6], "P")         # mb_type B prefix 27..32 (32: suffix bin 0)
put(33, "MB_TYPE", 1, [8, 9, 10], "P")                 # mb_type B suffix 33..35
put(36, "B8_TYPE", 1, range(4), "P")                   # sub_mb_type B
put(40, "MV_RES", 0, [0, 2, 3], "P")                   # mvd x bin 0
put(43, "MV_RES", 1, range(4), "P")                    # mvd x bins 1..
put(47, "MV_RES", 0, [5, 7, 8], "P")                   # mvd y bin 0
put(50, "MV_RES", 1, range(5, 9), "P")                 # mvd y bins 1..
put(54, "REF_NO", 0, range(6), "P")                    # ref_idx
put(60, "DELTA_QP", 0, range(4), IP)                   # mb_qp_delta
put(64, "CIPR", 0, range(4), IP)                       # intra_chroma_pred_mode
put(68, "IPR", 0, range(2), IP)                        # prev_intra*_pred_mode_flag, rem_intra*_pred_mode
put(70, "MB_AFF", 0, range(3), IP)                     # mb_field_decoding_flag
for b in range(3):
    put(73 + 4 * b, "CBP", b, range(4), IP)            # coded_block_pattern luma / chroma bins
put(399, "TRANSFORM_SIZE", 0, range(3), IP)            # transform_size_8x8_flag

# Residual contexts per ctxBlockCat: JM row of BCBP / MAP / LAST / ONE+ABS (type2ctx_bcbp,
# type2ctx_map of JM's block types), whether JM indexes MAP / LAST by levelListIdx + 1 (AC),
# number of significance / last contexts, and the ctxIdx offsets (coded_block_flag, significance
# frame / field, last frame / field, coeff_abs_level_minus1).
CATS = [
    # cat, bcbp row, map row, ac, n sig, n last, n abs, cbf, sig frame, sig field, last frame, last field, abs
    (0, 0, 0, 0, 15, 15, 10, 85, 105, 277, 166, 338, 227),
    (1, 1, 1, 1, 14, 14, 10, 89, 120, 292, 181, 353, 237),
    (2, 4, 5, 0, 15, 15, 10, 93, 134, 306, 195, 367, 247),
    (3, 5, 6, 0, 3, 3, 9, 97, 149, 321, 210, 382, 257),
    (4, 6, 7, 1, 14, 14, 10, 101, 152, 324, 213, 385, 266),
    (5, 2, 2, 0, 15, 9, 10, 1012, 402, 436, 417, 451, 426),
    (6, 10, 10, 0, 15, 15, 10, 460, 484, 776, 572, 864, 952),
    (7, 11, 11, 1, 14, 14, 10, 464, 499, 791, 587, 879, 962),
    (8, 14, 15, 0, 15, 15, 10, 468, 513, 805, 601, 893, 972),
    (9, 12, 12, 0, 15, 9, 10, 1016, 660, 675, 690, 699, 708),
    (10, 16, 16, 0, 15, 15, 10, 472, 528, 820, 616, 908, 982),
    (11, 17, 17, 1, 14, 14, 10, 476, 543, 835, 631, 923, 992),
    (12, 20, 21, 0, 15, 15, 10, 480, 557, 849, 645, 937, 1002),
    (13, 18, 18, 0, 15, 9, 10, 1020, 718, 733, 748, 757, 766),
]
for cat, brow, mrow, ac, nsig, nlast, nabs, cbf, sf, sfl, lf, lfl, ab in CATS:
    put(cbf, "BCBP", brow, range(4), IP)
    put(sf, "MAP", mrow, range(ac, ac + nsig), IP)
    put(sfl, "FLD_MAP", mrow, range(ac, ac + nsig), IP)
    put(lf, "LAST", mrow, range(ac, ac + nlast), IP)
    put(lfl, "FLD_LAST", mrow, range(ac, ac + nlast), IP)
    put(ab, "ONE", brow, range(5), IP)
    put(ab + 5, "ABS", brow, range(nabs - 5), IP)

assert sorted(MAP) == [k for k in range(1024) if k != 276], "ctxIdx map has gaps or overlaps"

lines = []
for k in sorted(MAP):
    table, row, col, classes = MAP[k]
    if "I" in classes:
        m, n = TABLES[table]["I"][0][row][col]
        lines.append(f"init {k} I {m} {n}")
    if "0" in classes or "P" in classes:
        for idc in range(3):
            m, n = TABLES[table]["P"][idc][row][col]
            lines.append(f"init {k} {idc} {m} {n}")

dec = read("app", "ldecod", "biaridecod.h")
for s, row in enumerate(array(dec, "rLPS_table_64x4")):
    for q, v in enumerate(row):
        lines.append(f"range_lps {s} {q} {v}")
for name, arr in [("trans_lps", "AC_next_state_LPS_64"), ("trans_mps", "AC_next_state_MPS_64")]:
    for s, v in enumerate(array(dec, arr)):
        lines.append(f"{name} {s} {v}")

cabac = read("app", "ldecod", "cabac.c")
for name, arr in [("sig8x8_frame", "pos2ctx_map8x8"), ("sig8x8_field", "pos2ctx_map8x8i"),
                  ("last8x8", "pos2ctx_last8x8")]:
    values = array(cabac, arr)
    # The last coefficient (63) has no significance / last flag (it is significant when no
    # earlier one was last); JM's maps carry an entry for it anyway.
    for i, v in enumerate(values[:63]):
        lines.append(f"{name} {i} {v}")

print("# scripts/avc_cabac_table_fixture.py <JM 19.1 source>: CABAC tables of ctx_tables.h, biaridecod.h, cabac.c")
print("\n".join(lines))
