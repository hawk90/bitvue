#!/usr/bin/env python3
"""Read `ffmpeg -bsf:v trace_headers` output on stdin; print each slice's pred_weight_table as
Rust tuples: (denom, delta_chroma_denom, [l0 entries], [l1 entries]) with entries
(luma_weight, luma_offset, [chroma_weight; 2], [delta_chroma_offset; 2])."""
import re, sys
slices, cur = [], None
for line in sys.stdin:
    line = re.sub(r"^\[trace_headers @ \w+\] ", "", line.rstrip())
    if line.startswith("Slice Segment Header"):
        cur = {}; slices.append(cur); continue
    m = re.match(r"\d+\s+(\S+)\s+\S+ = (-?\d+)$", line)
    if m and cur is not None:
        cur[m.group(1)] = int(m.group(2))
out = []
for s in slices:
    if "luma_log2_weight_denom" not in s:
        out.append("None"); continue
    d = s["luma_log2_weight_denom"]; dc = s.get("delta_chroma_log2_weight_denom", 0)
    # ChromaArrayType 0 (--mono): no chroma syntax, the parser keeps weights 1 << 0
    cd = 0 if "--mono" in sys.argv else d + dc
    lists = []
    for l in (0, 1):
        n = s.get(f"num_ref_idx_l{l}_active_minus1", -1) + 1 if f"luma_weight_l{l}_flag[0]" in s else 0
        ents = []
        for i in range(n):
            lf = s.get(f"luma_weight_l{l}_flag[{i}]", 0); cf = s.get(f"chroma_weight_l{l}_flag[{i}]", 0)
            lw = (1 << d) + (s[f"delta_luma_weight_l{l}[{i}]"] if lf else 0)
            lo = s[f"luma_offset_l{l}[{i}]"] if lf else 0
            cw = [(1 << cd) + (s[f"delta_chroma_weight_l{l}[{i}][{j}]"] if cf else 0) for j in (0, 1)]
            co = [s[f"chroma_offset_l{l}[{i}][{j}]"] if cf else 0 for j in (0, 1)]
            ents.append(f"({lw}, {lo}, [{cw[0]}, {cw[1]}], [{co[0]}, {co[1]}])")
        lists.append("vec![" + ", ".join(ents) + "]")
    out.append(f"Some(({d}, {dc}, {lists[0]}, {lists[1]}))")
print(",\n".join(out))
