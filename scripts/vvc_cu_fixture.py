#!/usr/bin/env python3
"""Luma coding units of a VTM block-statistics trace, one line per CU.

VTM built with -DENABLE_TRACING=ON decodes with
  DecoderApp -b clip.266 --TraceFile=t.txt --TraceRule="D_BLOCK_STATISTICS_ALL:poc>=0"
(VTM 24.0 throws on IBC CUs in dtrace_blockstatistics.cpp's writeAllData; replace that THROW with
a no-op). Output: `poc x y w h mode skip merge` with mode 0 inter, 1 intra, 2 IBC, 3 palette
(VTM's PredMode) of luma and single-tree CUs, skip/merge 0/1 (merge 1 for skip CUs; -1 when VTM does not print it), in
decoding order per POC.
"""
import re
import sys

LINE = re.compile(r"BlockStat: POC (\d+) @\(\s*(\d+),\s*(\d+)\) \[\s*(\d+)x\s*(\d+)\] (\w+)=(.*)$")


def main(path):
    cus = {}  # (poc, x, y, w, h) -> dict, insertion ordered
    for line in open(path):
        m = LINE.match(line)
        if not m:
            continue
        poc, x, y, w, h = (int(v) for v in m.groups()[:5])
        key, val = m.group(6), m.group(7)
        if key.endswith("_Chroma") or key.startswith("MotionBuf"):
            continue
        if key == "PredMode":
            cus.setdefault((poc, x, y, w, h), {})["mode"] = int(val)
        elif key == "OtherPredMode":
            cus.setdefault((poc, x, y, w, h), {})["mode"] = int(val)
        elif key in ("SkipFlag", "MergeFlag", "InterDir"):
            cus.setdefault((poc, x, y, w, h), {})[key] = int(val)
        elif key in ("MVDL0", "MVDL1"):
            mv = [int(v) for v in val.strip("{}").split(",")]
            cus.setdefault((poc, x, y, w, h), {})[key] = mv
    for (poc, x, y, w, h), d in cus.items():
        # Chroma CUs of a dual tree have an empty luma block.
        if "mode" not in d or w == 0 or h == 0:
            continue
        skip = d.get("SkipFlag", 0)
        merge = 1 if skip else d.get("MergeFlag", -1)
        inter_dir = d.get("InterDir", -1) if not skip and merge == 0 else -1
        l0 = d.get("MVDL0", [0, 0]) if inter_dir in (1, 3) else [0, 0]
        l1 = d.get("MVDL1", [0, 0]) if inter_dir in (2, 3) else [0, 0]
        print(poc, x, y, w, h, d["mode"], skip, merge, inter_dir, *l0, *l1)


if __name__ == "__main__":
    main(sys.argv[1])
