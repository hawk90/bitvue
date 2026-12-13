#!/usr/bin/env python3
"""AV1 spec oracle for the default CDF tables (#785).

Reads the `Default_*_Cdf` tables of the AV1 specification's markdown sources (section 10,
"Additional tables"; the block size numbering of section 6.10.4 semantics) and lays them out the
way `CdfContext`'s accessors hand them out: one row per accessor call, in this crate's descending
form (`32768 - v` for every value of the spec's ascending row, its trailing count slot kept).
`crates/bitvue-av1-codec/tests/cdf_defaults_oracle.rs` builds the same rows from
`CdfContext::new_with_qcat` through the accessors and compares.

The spec is not in the repository (it lives in the gitignored `.refs/`), so the committed oracle
holds digests, not values: one line `<accessor> <qcat> <rows> <fnv1a64>` per accessor and qindex
bucket, the hash taken over that accessor's rows sorted as text (`<call> <v> <v> ...\\n` each).
Which spec table and index each call maps to is written out below, independently of the crate.

    scripts/av1_cdf_oracle.py .refs/av1-spec > crates/bitvue-av1-codec/tests/cdf_defaults_oracle.txt
    scripts/av1_cdf_oracle.py .refs/av1-spec --rows [accessor]   # the rows themselves, to diff

A few rows have no spec table behind them; they are slots the crate keeps but never reads, with
the neutral value dav1d (`src/cdf.c`) also keeps there. They are marked `PLACEHOLDER` below.
"""
import ast
import os
import re
import sys

SCALE = 32768


def parse_tables(text):
    """`Default_X_Cdf` -> nested lists of ints, from every `Default_X_Cdf[...] = { ... }` block."""
    text = re.sub(r"//[^\n]*", "", text)
    tables = {}
    for m in re.finditer(r"(Default_\w+_Cdf)\s*((?:\[[^\]]*\]\s*)+)=\s*\{", text):
        name, pos, depth = m.group(1), m.end() - 1, 0
        end = pos
        while True:
            c = text[end]
            depth += c == "{"
            depth -= c == "}"
            end += 1
            if depth == 0:
                break
        body = text[pos:end].replace("{", "[").replace("}", "]")
        # A few rows spell 16384 as `128 * 128`.
        body = re.sub(r"(\d+)\s*\*\s*(\d+)", lambda p: str(int(p[1]) * int(p[2])), body)
        tables[name] = ast.literal_eval(body)
    return tables


def block_sizes(semantics):
    """MiSize name (`4x16`) -> spec index, from the `subsize` table of the semantics."""
    sizes = {}
    for idx, w, h in re.findall(r"^\|\s*(\d+)\s*\|\s*BLOCK_(\d+)X(\d+)\s*$", semantics, re.M):
        sizes.setdefault(f"{w}x{h}", int(idx))
    if len(sizes) != 22:
        sys.exit(f"found {len(sizes)} block sizes in the semantics, expected 22")
    return sizes


def ours(row):
    """A spec CDF row (ascending, `32768` last, then the count) in this crate's descending form."""
    if row[-2] != SCALE or row[-1] != 0:
        sys.exit(f"not a spec CDF row: {row}")
    return [SCALE - v for v in row[:-1]] + [row[-1]]


def placeholder(*probs):
    """PLACEHOLDER: a row the crate keeps but never reads (see the module doc)."""
    return list(probs) + [SCALE, 0]


# Our accessors' size-indexed tables, index -> MiSize, as the crate's callers index them.
MOTION_MODE_SIZES = ["8x8", "8x16", "16x8", "16x16", "16x32", "32x16", "32x32", "32x64", "64x32",
                     "64x64", "64x128", "128x64", "128x128", "8x32", "16x64", "32x8", "64x16"]
WEDGE_SIZES = ["8x8", "8x16", "16x8", "16x16", "16x32", "32x16", "32x32", "8x32", "32x8"]
# `tile::BlockSize` variants, in declaration order (the test spells them out by name).
BLOCK_SIZE_VARIANTS = ["4x4", "4x8", "8x4", "8x8", "8x16", "16x8", "16x16", "16x32", "32x16",
                       "32x32", "32x64", "64x32", "64x64", "64x128", "128x64", "128x128", "16x4",
                       "32x8", "64x16", "128x32", "4x16", "8x32", "16x64", "32x128"]
# Transform block sizes the residual reader passes to the `eob_bin` accessors (dims capped at 32).
EOB_DIMS = [4, 8, 16, 32]


def rows(t, sizes):
    """`{accessor: {qcat: [(call, values)]}}` for every accessor call the test makes."""
    out = {}

    def add(name, call, value, qcat=None):
        for q in range(4) if qcat is None else [qcat]:
            out.setdefault(name, {}).setdefault(q, []).append((f"{name}({call})", value))

    def each(name, table, n, row=lambda i: i):
        for i in range(n):
            add(name, str(i), ours(table[row(i)]))

    for log2, w in zip(range(3, 8), [8, 16, 32, 64, 128]):
        for ctx in range(4):
            add("partition", f"{log2},{ctx}", ours(t[f"Default_Partition_W{w}_Cdf"][ctx]))
    for ctx in range(4):  # PLACEHOLDER: 4x4 never reads a partition symbol; one-symbol slot
        add("partition", f"2,{ctx}", ours([SCALE, 0]))
    each("skip", t["Default_Skip_Cdf"], 3)
    each("skip_mode", t["Default_Skip_Mode_Cdf"], 3)
    each("intra", t["Default_Is_Inter_Cdf"], 4)
    each("y_mode", t["Default_Y_Mode_Cdf"], 4)
    for i, size in enumerate(MOTION_MODE_SIZES):
        add("motion_mode", str(i), ours(t["Default_Motion_Mode_Cdf"][sizes[size]]))
        add("obmc", str(i), ours(t["Default_Use_Obmc_Cdf"][sizes[size]]))
    # interintra/interintra_mode: ctx = Size_Group[MiSize] - 1 in the spec, the crate indexes by
    # Size_Group itself; group 0 (blocks under 8x8) never allows interintra.
    add("interintra", "0", ours(placeholder(16384)))  # PLACEHOLDER
    add("interintra_mode", "0", ours(placeholder(8192, 16384, 24576)))  # PLACEHOLDER
    for g in range(1, 4):
        add("interintra", str(g), ours(t["Default_Inter_Intra_Cdf"][g - 1]))
        add("interintra_mode", str(g), ours(t["Default_Inter_Intra_Mode_Cdf"][g - 1]))
    for i, size in enumerate(WEDGE_SIZES):
        if i < 7:  # interintra wedge is not allowed for 8x32 / 32x8
            add("interintra_wedge", str(i), ours(t["Default_Wedge_Inter_Intra_Cdf"][sizes[size]]))
        add("wedge_comp", str(i), ours(t["Default_Compound_Type_Cdf"][sizes[size]]))
        add("wedge_idx", str(i), ours(t["Default_Wedge_Index_Cdf"][sizes[size]]))
    each("mask_comp", t["Default_Comp_Group_Idx_Cdf"], 6)
    each("jnt_comp", t["Default_Compound_Idx_Cdf"], 6)
    for d in range(2):  # spec ctx = (dir * 2 + compound) * 4 + type; the crate splits off dir
        for c in range(8):
            add("filter", f"{d},{c}", ours(t["Default_Interp_Filter_Cdf"][d * 8 + c]))
    each("drl_bit", t["Default_Drl_Mode_Cdf"], 3)
    each("seg_pred", t["Default_Segment_Id_Predicted_Cdf"], 3)
    each("seg_id", t["Default_Segment_Id_Cdf"], 3)
    for b in range(7):
        for c in range(3):
            add("pal_y", f"{b},{c}", ours(t["Default_Palette_Y_Mode_Cdf"][b][c]))
    each("pal_uv", t["Default_Palette_Uv_Mode_Cdf"], 2)
    for p, plane in enumerate(["Y", "Uv"]):
        for b in range(7):
            add("pal_sz", f"{p},{b}", ours(t[f"Default_Palette_{plane}_Size_Cdf"][b]))
        for n in range(2, 9):
            for c in range(5):
                add("color_map", f"{p},{n},{c}",
                    ours(t[f"Default_Palette_Size_{n}_{plane}_Color_Cdf"][c]))
    each("angle_delta", t["Default_Angle_Delta_Cdf"], 8)
    for m in range(13):
        add("uv_mode", f"0,{m}", ours(t["Default_Uv_Mode_Cfl_Not_Allowed_Cdf"][m]))
        add("uv_mode", f"1,{m}", ours(t["Default_Uv_Mode_Cfl_Allowed_Cdf"][m]))
    add("cfl_sign", "", ours(t["Default_Cfl_Sign_Cdf"]))
    each("cfl_alpha", t["Default_Cfl_Alpha_Cdf"], 6)
    for size in BLOCK_SIZE_VARIANTS:
        if size in sizes:
            add("use_filter_intra", size, ours(t["Default_Filter_Intra_Cdf"][sizes[size]]))
        else:  # PLACEHOLDER: 128x32 / 32x128 are not AV1 block sizes
            add("use_filter_intra", size, ours(placeholder(16384)))
    add("filter_intra_mode", "", ours(t["Default_Filter_Intra_Mode_Cdf"]))
    for cat in range(7):  # spec ctx = cat * 3 + above + left
        for c in range(3):
            add("txpart", f"{cat},{c}", ours(t["Default_Txfm_Split_Cdf"][cat * 3 + c]))
    for a in range(5):
        for l in range(5):
            add("kfym", f"{a},{l}", ours(t["Default_Intra_Frame_Y_Mode_Cdf"][a][l]))
    each("newmv_mode", t["Default_New_Mv_Cdf"], 6)
    each("globalmv_mode", t["Default_Zero_Mv_Cdf"], 2)
    each("refmv_mode", t["Default_Ref_Mv_Cdf"], 6)
    each("compound_mode", t["Default_Compound_Mode_Cdf"], 8)
    add("mv_joint", "", ours(t["Default_Mv_Joint_Cdf"]))
    for comp in range(2):
        mv = lambda field, v: add("mv_comp", f"{comp}.{field}", ours(v))
        mv("sign", t["Default_Mv_Sign_Cdf"])
        mv("classes", t["Default_Mv_Class_Cdf"][comp])
        mv("class0", t["Default_Mv_Class0_Bit_Cdf"])
        for i in range(2):
            mv(f"class0_fp{i}", t["Default_Mv_Class0_Fr_Cdf"][comp][i])
        for i in range(10):
            mv(f"class_n{i}", t["Default_Mv_Bit_Cdf"][i])
        mv("class_n_fp", t["Default_Mv_Fr_Cdf"][comp])
        mv("class0_hp", t["Default_Mv_Class0_Hp_Cdf"])
        mv("class_n_hp", t["Default_Mv_Hp_Cdf"])
    add("delta_q", "", ours(t["Default_Delta_Q_Cdf"]))
    for i in range(5):  # DeltaLFCdf and the four DeltaLFMultiCdf copies
        add("delta_lf", str(i), ours(t["Default_Delta_Lf_Cdf"]))

    # Coefficient tables: one per qindex bucket; plane type 0 is luma, 1 chroma.
    for q in range(4):
        for chroma, suffix, n_tx in [(0, "", 5), (1, "_chroma", 4)]:
            for tx in range(n_tx):
                for c in range(6 if chroma else 7):  # chroma txb_skip contexts start at 7
                    add(f"txb_skip{suffix}", f"{tx},{c}",
                        ours(t["Default_Txb_Skip_Cdf"][q][tx][c + 7 * chroma]), q)
                for b in range(11):  # spec ctx = eobPt - 3, the crate indexes by eob_bin = eobPt - 1
                    value = (placeholder(16384) if b < 2  # PLACEHOLDER: no extra bit below eobPt 3
                             else t["Default_Eob_Extra_Cdf"][q][tx][chroma][b - 2])
                    add(f"eob_hi_bit{suffix}", f"{tx},{b}", ours(value), q)
                for c in range(4):
                    add(f"coeff_base_eob{suffix}", f"{tx},{c}",
                        ours(t["Default_Coeff_Base_Eob_Cdf"][q][tx][chroma][c]), q)
                for c in range(41):  # the spec's 42nd context is never selected
                    add(f"coeff_base{suffix}", f"{tx},{c}",
                        ours(t["Default_Coeff_Base_Cdf"][q][tx][chroma][c]), q)
                if tx < 4:  # coeff_br: 32x32 and 64x64 share a bucket
                    for c in range(21):
                        add(f"coeff_br{suffix}", f"{tx},{c}",
                            ours(t["Default_Coeff_Br_Cdf"][q][tx][chroma][c]), q)
            for c in range(3):
                add(f"dc_sign{suffix}", str(c), ours(t["Default_Dc_Sign_Cdf"][q][chroma][c]), q)
            for w in EOB_DIMS:
                for h in EOB_DIMS:
                    area = w * h
                    for is_1d in range(2):
                        table = t[f"Default_Eob_Pt_{area}_Cdf"][q][chroma]
                        value = table[is_1d] if area <= 256 else table
                        add(f"eob_bin{suffix}", f"{w},{h},{is_1d}", ours(value), q)

    for tx in range(2):
        for m in range(13):
            add("txtp_intra1", f"{tx},{m}", ours(t["Default_Intra_Tx_Type_Set1_Cdf"][tx][m]))
    for tx in range(3):
        for m in range(13):
            add("txtp_intra2", f"{tx},{m}", ours(t["Default_Intra_Tx_Type_Set2_Cdf"][tx][m]))
    each("txtp_inter1", t["Default_Inter_Tx_Type_Set1_Cdf"], 2)
    add("txtp_inter2", "", ours(t["Default_Inter_Tx_Type_Set2_Cdf"]))
    each("txtp_inter3", t["Default_Inter_Tx_Type_Set3_Cdf"], 4)
    for depth, size in zip(range(1, 5), ["8x8", "16x16", "32x32", "64x64"]):
        for c in range(3):
            add("txsz", f"{depth},{c}", ours(t[f"Default_Tx_{size}_Cdf"][c]))
    each("comp_mode", t["Default_Comp_Mode_Cdf"], 5)
    each("comp_ref_type", t["Default_Comp_Ref_Type_Cdf"], 5)
    for c in range(3):
        for n in range(6):
            add(f"single_ref_p{n + 1}", str(c), ours(t["Default_Single_Ref_Cdf"][c][n]))
        for n, name in enumerate(["comp_ref", "comp_ref_p1", "comp_ref_p2"]):
            add(name, str(c), ours(t["Default_Comp_Ref_Cdf"][c][n]))
        for n, name in enumerate(["comp_bwdref", "comp_bwdref_p1"]):
            add(name, str(c), ours(t["Default_Comp_Bwd_Ref_Cdf"][c][n]))
        for n, name in enumerate(["uni_comp_ref", "uni_comp_ref_p1", "uni_comp_ref_p2"]):
            add(name, str(c), ours(t["Default_Uni_Comp_Ref_Cdf"][c][n]))
    add("use_intrabc", "", ours(t["Default_Intrabc_Cdf"]))
    add("restore_switchable", "", ours(t["Default_Restoration_Type_Cdf"]))
    add("restore_wiener", "", ours(t["Default_Use_Wiener_Cdf"]))
    add("restore_sgrproj", "", ours(t["Default_Use_Sgrproj_Cdf"]))
    return out


def text_rows(group):
    return sorted(f"{call} {' '.join(map(str, v))}\n" for call, v in group)


def fnv1a64(data):
    h = 0xcbf29ce484222325
    for b in data:
        h = ((h ^ b) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return h


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    spec = sys.argv[1]
    read = lambda name: open(os.path.join(spec, name), encoding="utf-8").read()
    tables = parse_tables(read("10.additional.tables.md"))
    out = rows(tables, block_sizes(read("07.bitstream.semantics.md")))
    if "--rows" in sys.argv:
        only = sys.argv[sys.argv.index("--rows") + 1:]
        for name in sorted(out):
            if only and name not in only:
                continue
            for q in range(4):
                for line in text_rows(out[name][q]):
                    sys.stdout.write(f"{q} {line}")
        return
    for name in sorted(out):
        for q in range(4):
            lines = text_rows(out[name][q])
            print(f"{name} {q} {len(lines)} {fnv1a64(''.join(lines).encode()):016x}")


if __name__ == "__main__":
    main()
