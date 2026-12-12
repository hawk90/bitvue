#!/usr/bin/env python3
"""FFmpeg trace_headers of an MPEG-1/MPEG-2 video elementary stream as a test fixture (#906).

usage: scripts/mpeg2_trace_fixture.py <clip.m2v> > crates/bitvue-mpeg2-codec/tests/fixtures/<clip>.trace

One block per header FFmpeg's CBS reads (the extradata copy it traces first is left out), in
stream order:

    @ <SEQ|SEQEXT|SEQDISP|GOP|PIC|PCE|SLICE|...>
    <bit position in the unit> <syntax element> <value>

Start codes, extension_start_code_identifier and marker bits are dropped; element names keep
FFmpeg's [i] subscripts (quantiser matrices are in bitstream (zigzag) order).
"""
import re, subprocess, sys

SECTIONS = {
    "Sequence Header": "SEQ",
    "Sequence Extension": "SEQEXT",
    "Sequence Display Extension": "SEQDISP",
    "Group of Pictures Header": "GOP",
    "Picture Header": "PIC",
    "Picture Coding Extension": "PCE",
    "Quant Matrix Extension": "QME",
    "Picture Display Extension": "PDE",
    "Slice Header": "SLICE",
    "User Data": "USER",
    "Sequence End": "SEQEND",
}
DROP = {"sequence_header_code", "extension_start_code", "extension_start_code_identifier",
        "group_start_code", "picture_start_code", "marker_bit", "user_data_start_code",
        "sequence_end_code"}

clip = sys.argv[1]
out = subprocess.run(["ffmpeg", "-v", "info", "-f", "mpegvideo", "-i", clip, "-c", "copy",
                      "-bsf:v", "trace_headers", "-f", "null", "-"],
                     capture_output=True, text=True).stderr
in_packets = False
section = None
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
        name = body.strip()
        if name == "Extension Data":
            continue
        section = SECTIONS.get(name, name.replace(" ", "_").upper())
        print(f"@ {section}")
        continue
    pos, name, value = m.groups()
    if name in DROP:
        continue
    print(pos, name, value)
