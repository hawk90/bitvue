#!/usr/bin/env python3
"""FFmpeg trace_headers of a VP9 IVF clip as a test fixture (#1125).

usage: scripts/vp9_trace_fixture.py [--label] <clip.ivf> > crates/bitvue-vp9/tests/fixtures/<clip>.trace

One block per traced unit, in stream order:

    @ <packet index> <frame index in the packet> F      uncompressed_header() + trailing_bits()
    @ <packet index> - SFI                               superframe_index()
    <bit position in the frame / index> <syntax element> <value>

FFmpeg's cbs_vp9 traces a superframe's index before its frames. Element names keep FFmpeg's
[i] subscripts and its `delta_q_*.delta_coded` / `segmentation_*_probs[i].prob_coded` style; an
increment() element read with zero bits (tile_cols_log2 at its minimum) has no bit string but
is a line all the same. --label heads each block with the clip file stem too (the synthetic
streams of ffmpeg_trace_oracle_test.rs, several in one fixture).
"""
import re, subprocess, sys

args = sys.argv[1:]
label = "--label" in args
clip = [a for a in args if not a.startswith("--")][0]
stem = clip.rsplit("/", 1)[-1].rsplit(".", 1)[0]
out = subprocess.run(["ffmpeg", "-v", "info", "-i", clip, "-c", "copy",
                      "-bsf:v", "trace_headers", "-f", "null", "-"],
                     capture_output=True, text=True).stderr
suffix = f" {stem}" if label else ""
packet = -1
frame = 0
for line in out.splitlines():
    if not line.startswith("[trace_headers"):
        continue
    body = line.split("] ", 1)[1]
    if body.startswith("Packet:"):
        packet += 1
        frame = 0
        continue
    if packet < 0:
        continue
    m = re.match(r"(\d+)\s+(\S+)\s+(?:[01]+\s+)?=\s+(-?\d+)$", body)
    if m:
        print(*m.groups())
    elif body.strip() == "Frame":
        print(f"@ {packet} {frame} F{suffix}")
        frame += 1
    elif body.strip() == "Superframe Index":
        print(f"@ {packet} - SFI{suffix}")
    else:
        sys.exit(f"unexpected trace line: {body!r}")
