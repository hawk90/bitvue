#!/usr/bin/env python3
"""FFmpeg oracle for AV1 reference -> displayed frame (#953).

Reads each IVF clip's frame headers with FFmpeg's `trace_headers` bitstream filter (an AV1
reader written independently of this repository), replays `refresh_frame_flags` /
`show_existing_frame` over the eight DPB slots, and prints, per IVF packet, the frame (0-based
packet index) each of the shown frame's seven references (LAST..ALTREF) is shown as:

1. the first packet that shows that exact decoded picture;
2. else the first packet from its decode on showing a picture with the same order hint (overlay);
3. else the packet that decoded it.

One line per clip with more than one packet: `<clip>\t<cell> <cell> ...`, a cell per packet:
`-` = the packet shows no inter frame, else seven comma-separated frames (`_` = an empty
slot), prefixed `=` when the packet repeats a picture (`show_existing_frame`): the references
that picture was decoded against. The output is
`crates/bitvue-av1-codec/tests/reference_pictures_oracle.txt`:

    scripts/av1_reference_oracle.py $(ls test_data/*.ivf | grep -v -e vp9 -e fuzz) \
        > crates/bitvue-av1-codec/tests/reference_pictures_oracle.txt
"""
import os
import re
import subprocess
import sys

FIELD = re.compile(r"\d+\s+(\S+)\s+[01]+ = (\d+)$")
REF = re.compile(r"ref_frame_idx\[(\d)\]")


def trace(path):
    """`enable_order_hint` and the frame headers of every packet, in order (dicts of fields)."""
    err = subprocess.run(
        ["ffmpeg", "-hide_banner", "-i", path, "-c", "copy", "-bsf:v", "trace_headers",
         "-f", "null", "-"],
        capture_output=True, text=True, check=True).stderr
    packets, packet, header, order_hints = [], None, None, True
    for line in err.splitlines():
        line = re.sub(r"^\[trace_headers @ \w+\] ", "", line)
        if m := re.match(r"\d+\s+enable_order_hint\s+[01] = (\d)$", line):
            order_hints = m.group(1) == "1"
        if line.startswith("Packet:"):
            packet, header = [], None
            packets.append(packet)
        elif packet is None:
            continue
        elif line in ("Frame Header", "Frame"):
            header = {"refs": [None] * 7}
            packet.append(header)
        elif line in ("Sequence Header", "Temporal Delimiter", "Metadata", "Padding",
                      "Redundant Frame Header", "Tile List"):
            header = None
        elif header is not None and (m := FIELD.match(line)):
            key, value = m.group(1), int(m.group(2))
            if r := REF.match(key):
                header["refs"][int(r.group(1))] = value
            else:
                header.setdefault(key, value)
    return order_hints, packets


def replay(order_hints, packets):
    slots, pictures, shown, refs = [None] * 8, [], [], []
    for i, headers in enumerate(packets):
        shows, packet_refs = [], None
        for h in headers:
            if h.get("show_existing_frame") == 1:
                held = slots[h["frame_to_show_map_idx"]]
                if held is not None and pictures[held]["type"] == 0:
                    slots = [held] * 8
                shows.append(held)
                # A repeat reports the references its picture was decoded against.
                if held is not None and pictures[held]["refs"] is not None:
                    packet_refs = ("=", pictures[held]["refs"])
                continue
            frame_type, show = h.get("frame_type", 0), h.get("show_frame", 1)
            pid = len(pictures)
            own = [slots[s] for s in h["refs"]] if None not in h["refs"] else None
            pictures.append({"oh": h.get("order_hint", 0), "at": i, "type": frame_type,
                             "refs": own})
            if show:
                shows.append(pid)
                if own is not None:
                    packet_refs = ("", own)
            flags = h.get("refresh_frame_flags", 0xFF if frame_type == 0 and show else None)
            if flags is None:
                raise SystemExit(f"packet {i}: no refresh_frame_flags")
            for s in range(8):
                if flags >> s & 1:
                    slots[s] = pid
        shown.append(shows[0] if len(shows) == 1 else None)
        refs.append(packet_refs if len(shows) == 1 else None)

    def frame_of(p):
        if p in shown:
            return shown.index(p)
        for j in range(pictures[p]["at"], len(packets)):
            if order_hints and shown[j] is not None and \
                    pictures[shown[j]]["oh"] == pictures[p]["oh"]:
                return j
        return pictures[p]["at"]

    return ["-" if r is None else r[0] + ",".join("_" if p is None else str(frame_of(p))
                                                  for p in r[1])
            for r in refs]


def main():
    for path in sys.argv[1:]:
        cells = replay(*trace(path))
        if len(cells) > 1:
            print(f"{os.path.basename(path)}\t{' '.join(cells)}")


if __name__ == "__main__":
    main()
