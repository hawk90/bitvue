#!/usr/bin/env python3
"""FFmpeg trace_headers of an H.264 clip as a test fixture (#1119).

usage: scripts/avc_trace_fixture.py [--label] <clip.h264> > crates/bitvue-avc/tests/fixtures/<clip>.trace

One block per SPS, PPS and slice header NAL unit of the stream (the extradata copy FFmpeg
traces first is left out), in stream order:

    @ <nal index> <SPS|PPS|SH>
    <bit position in the NAL unit> <syntax element> <value>

The NAL index counts every NAL unit (AUD, SEI included) the way bitvue_avc::parse_nal_units
does; element names keep FFmpeg's [i] subscripts. A slice header block ends with FFmpeg's
cabac_alignment_one_bit lines when the slice is CABAC coded. --label heads each block with the
clip file stem too (the synthetic streams of ffmpeg_trace_oracle_test.rs, several in one
fixture).
"""
import re, subprocess, sys

SECTIONS = {"Sequence Parameter Set": "SPS", "Picture Parameter Set": "PPS",
            "Slice Header": "SH"}
args = sys.argv[1:]
label = "--label" in args
clip = [a for a in args if not a.startswith("--")][0]
stem = clip.rsplit("/", 1)[-1].rsplit(".", 1)[0]
out = subprocess.run(["ffmpeg", "-v", "info", "-f", "h264", "-i", clip, "-c", "copy",
                      "-bsf:v", "trace_headers", "-f", "null", "-"],
                     capture_output=True, text=True).stderr
nal = -1
title = None
section = None
in_packets = False
for line in out.splitlines():
    if not line.startswith("[trace_headers"):
        continue
    body = line.split("] ", 1)[1]
    if body.startswith("Packet:"):
        in_packets = True
        continue
    if not in_packets:
        continue
    m = re.match(r"(\d+)\s+(\S+)\s+\S+\s+=\s+(-?\d+)$", body)
    if not m:
        # A NAL unit title, or an SEI message title inside an SEI NAL unit.
        title = body.strip()
        continue
    pos, name, value = m.groups()
    if name == "forbidden_zero_bit":
        nal += 1
        section = SECTIONS.get(title)
        if section:
            print(f"@ {nal} {section}" + (f" {stem}" if label else ""))
    if section:
        print(pos, name, value)
