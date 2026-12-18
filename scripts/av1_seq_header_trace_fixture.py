#!/usr/bin/env python3
"""FFmpeg trace_headers of AV1 IVF clips' OBU headers and sequence headers as a test fixture (#1126).

usage: scripts/av1_seq_header_trace_fixture.py <clip.ivf> ... > <fixture>

The clips are every AV1 IVF file of test_data (fourcc AV01) but the fuzz-corrupted ones:

    for f in test_data/*.ivf; do case $f in *fuzz*) continue;; esac
        [ "$(head -c 12 $f | tail -c 4)" = AV01 ] && echo $f; done |
    xargs scripts/av1_seq_header_trace_fixture.py \
        > crates/bitvue-av1-codec/tests/sequence_header_oracle.txt

(the synthetic streams: see `sequence_header_oracle.rs`).

FFmpeg's `trace_headers` filter reads the clips with cbs_av1 (an AV1 reader written
independently of this repository). For every packet one line lists the header of each OBU in it,
in order:

    obus <clip> <packet> <type>,<extension_flag>,<has_size_field>,<temporal_id>,<spatial_id>,<obu_size> ...

(`temporal_id` / `spatial_id` are `-` without an extension, `obu_size` is `-` without a size
field.) Every Sequence Header OBU is a block of FFmpeg's trace lines, from `obu_forbidden_bit`
through the trailing bits:

    @ <clip> <packet> <OBU index in the packet>
    <bit position in the OBU> <syntax element> <value>

Element names keep FFmpeg's `[i]` subscripts. The extradata copy FFmpeg traces before the first
packet is left out. `-copyinkf` keeps packets without a key frame, which ffmpeg drops by default:
the synthetic streams of the test are a temporal delimiter and a sequence header only.
`crates/bitvue-av1-codec/tests/sequence_header_oracle.rs` reads the same clips with the
sidecar's path and writes each parsed sequence header back with a test-side writer: the writer's
trace must equal these lines and its bytes the OBU's bytes.
"""
import os
import re
import subprocess
import sys

FIELD = re.compile(r"(\d+)\s+(\S+)\s+[01]*\s*=\s+(-?\d+)$")


def trace(path):
    err = subprocess.run(
        ["ffmpeg", "-hide_banner", "-i", path, "-c", "copy", "-copyinkf", "-bsf:v",
         "trace_headers", "-f", "null", "-"],
        capture_output=True, text=True, check=True).stderr
    packets = []  # per packet, the trace lines of each OBU
    blocks = []  # (packet, obu index, [(pos, name, value)])
    current = None  # the trace lines of the OBU being read
    for line in err.splitlines():
        if not line.startswith("[trace_headers"):
            continue
        body = line.split("] ", 1)[1]
        if body.startswith("Packet:"):
            packets.append([])
            current = None
            continue
        if not packets:
            continue  # extradata
        if body == "OBU header":
            current = []
            packets[-1].append(current)
            continue
        if body == "Sequence Header":
            blocks.append((len(packets) - 1, len(packets[-1]) - 1, current))
            continue
        m = FIELD.match(body)
        if not m:
            continue  # a section title (Temporal Delimiter, Frame, ...)
        pos, name, value = int(m.group(1)), m.group(2), int(m.group(3))
        if current is not None:
            current.append((pos, name, value))
    return packets, blocks


HEADER = ("obu_forbidden_bit", "obu_type", "obu_extension_flag", "obu_has_size_field",
          "obu_reserved_1bit", "temporal_id", "spatial_id", "extension_header_reserved_3bits",
          "obu_size")


def obu_header(lines):
    """The OBU header elements of an OBU's trace lines (they come first)."""
    h = {}
    for _, name, value in lines:
        if name not in HEADER or name in h:
            break
        h[name] = value
    return h


def main():
    for path in sys.argv[1:]:
        clip = os.path.basename(path)
        packets, blocks = trace(path)
        by_packet = {}
        for b in blocks:
            by_packet.setdefault(b[0], []).append(b)
        for p, obus in enumerate(packets):
            specs = []
            for lines in obus:
                h = obu_header(lines)
                g = lambda k: str(h[k]) if k in h else "-"
                specs.append(",".join([g("obu_type"), g("obu_extension_flag"),
                                       g("obu_has_size_field"), g("temporal_id"),
                                       g("spatial_id"), g("obu_size")]))
            print(f"obus {clip} {p} " + " ".join(specs))
            for _, index, lines in by_packet.get(p, []):
                print(f"@ {clip} {p} {index}")
                for pos, name, value in lines:
                    print(pos, name, value)


if __name__ == "__main__":
    main()
