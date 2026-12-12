#!/usr/bin/env python3
"""FFmpeg trace_headers of an H.266 clip as a test fixture (#974, #975).

usage: scripts/vvc_trace_fixture.py [--sps-only | --label] <clip.266> > crates/bitvue-vvc/tests/fixtures/<clip>.trace

One block per SPS, PPS, picture header and slice header NAL unit of the stream (the extradata
copy FFmpeg traces first is left out), in stream order:

    @ <nal index> <SPS|PPS|PH|SH>
    <bit position in the NAL unit> <syntax element> <value>

--sps-only keeps the first SPS block only, headed `@ 0 SPS <clip file stem>` (the synthetic
SPS fixture of sps_synthetic_test.rs, one clip per SPS). --label keeps every block and heads
each with the clip file stem too (slice_synthetic_test.rs, several streams in one fixture).

The NAL index counts every NAL unit (AUD, SEI, APS included) the way
bitvue_vvc::parse_nal_units does; element names keep FFmpeg's [i] subscripts.
"""
import re, subprocess, sys

SECTIONS = {"Sequence Parameter Set": "SPS", "Picture Parameter Set": "PPS",
            "Picture Header": "PH", "Slice Header": "SH"}
args = sys.argv[1:]
sps_only = "--sps-only" in args
label = sps_only or "--label" in args
clip = [a for a in args if not a.startswith("--")][0]
out = subprocess.run(["ffmpeg", "-v", "info", "-f", "vvc", "-i", clip, "-c", "copy",
                      "-bsf:v", "trace_headers", "-f", "null", "-"],
                     capture_output=True, text=True).stderr
nal = -1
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
        section = SECTIONS.get(body.strip())
        continue
    pos, name, value = m.groups()
    if name == "forbidden_zero_bit":
        nal += 1
        if sps_only and nal > 0:
            break
        if section:
            stem = clip.rsplit("/", 1)[-1].rsplit(".", 1)[0]
            print(f"@ {nal} {section}" + (f" {stem}" if label else ""))
    if section:
        print(pos, name, value)
