#!/usr/bin/env python3
"""FFmpeg trace_headers of an H.265 clip as a test fixture (#1120).

usage: scripts/hevc_trace_fixture.py <clip.hevc> > crates/bitvue-hevc/tests/fixtures/<clip>.trace

One block per VPS, SPS, PPS and slice segment header NAL unit of the stream (the extradata
copy FFmpeg traces first is left out), in stream order:

    @ <nal index> <VPS|SPS|PPS|SH>
    <bit position in the NAL unit> <syntax element> <value>

The NAL index counts every NAL unit of the Annex B stream (AUD, SEI, EOS included) the way
bitvue_hevc::parse_nal_units does; element names keep FFmpeg's [i] subscripts.

FFmpeg traces packet by packet (one access unit each, split like its HEVC parser) and stops a
packet at the first NAL unit it cannot read, so a unit is mapped to its NAL index through the
access units of the stream, and the units of a packet after a failed one have no block. Such
units are listed on stderr; a unit whose reading failed is still written (its trace up to the
failure) with ` failed` after the kind.
"""
import re, subprocess, sys

SECTIONS = {"Video Parameter Set": "VPS", "Sequence Parameter Set": "SPS",
            "Picture Parameter Set": "PPS", "Slice Segment Header": "SH"}
HEADER_TYPES = {32: "VPS", 33: "SPS", 34: "PPS"}


def is_slice(nut):
    return nut <= 9 or 16 <= nut <= 21


def nal_units(data):
    """(nal_unit_type, first byte after the 2-byte header) of every NAL unit, start codes
    found like bitvue_hevc::find_nal_units (00 00 01, with or without a leading 00)."""
    starts = [m.end() for m in re.finditer(b"\x00\x00\x01", data)]
    units = []
    for i, s in enumerate(starts):
        end = starts[i + 1] - 3 if i + 1 < len(starts) else len(data)
        nal = data[s:end]
        if len(nal) < 2:
            continue
        units.append(((nal[0] >> 1) & 0x3F, nal[2] if len(nal) > 2 else 0))
    return units


def access_units(units):
    """NAL indices per packet, split like FFmpeg's hevc_find_frame_end."""
    packets, found = [[]], False
    for idx, (nut, first_byte) in enumerate(units):
        if 32 <= nut <= 37 or nut == 39 or 41 <= nut <= 44 or 48 <= nut <= 55:
            if found:
                packets.append([])
                found = False
        elif is_slice(nut) and first_byte >> 7:
            if found:
                packets.append([])
            found = True
        packets[-1].append(idx)
    return [p for p in packets if p]


def main():
    clip = sys.argv[1]
    data = open(clip, "rb").read()
    units = nal_units(data)
    packets = access_units(units)
    out = subprocess.run(["ffmpeg", "-v", "info", "-f", "hevc", "-i", clip, "-c", "copy",
                          "-bsf:v", "trace_headers", "-f", "null", "-"],
                         capture_output=True, text=True).stderr

    # Traced units per packet: [(nal_unit_type, section, lines, failed)].
    traced, section, in_packets = [], None, False
    for line in out.splitlines():
        if re.search(r"Packet: \d+ bytes", line):
            in_packets = True
            traced.append([])
            continue
        if not in_packets or not line.startswith("[trace_headers"):
            continue
        body = line.split("] ", 1)[1]
        m = re.match(r"Failed to read unit (\d+)", body)
        if m:
            traced[-1][-1][3] = int(m.group(1))
            continue
        m = re.match(r"(\d+)\s+(\S+)\s+\S+\s+=\s+(-?\d+)$", body)
        if not m:
            section = SECTIONS.get(body.strip())
            continue
        pos, name, value = m.groups()
        if name == "forbidden_zero_bit":
            traced[-1].append([None, section, [], None])
        if name == "nal_unit_type" and traced[-1][-1][0] is None:
            traced[-1][-1][0] = int(value)
        traced[-1][-1][2].append((pos, name, value))

    if len(traced) != len(packets):
        sys.exit(f"{clip}: {len(traced)} FFmpeg packets, {len(packets)} access units")
    for pkt, (au, tus) in enumerate(zip(packets, traced)):
        k = 0
        failed_at = None
        for nut, sec, lines, failed in tus:
            # Units FFmpeg does not decompose (no trace) are skipped over.
            while k < len(au) and units[au[k]][0] != nut:
                k += 1
            if k == len(au):
                sys.exit(f"{clip}: packet {pkt}: traced unit type {nut} not in the access unit")
            if failed is not None:
                if failed != k:
                    sys.exit(f"{clip}: packet {pkt}: failed unit {failed}, mapped to {k}")
                failed_at = k
            kind = HEADER_TYPES.get(nut, "SH" if is_slice(nut) else None)
            if kind:
                assert sec == kind, (clip, pkt, nut, sec)
                print(f"@ {au[k]} {kind}" + (" failed" if failed is not None else ""))
                for pos, name, value in lines:
                    print(pos, name, value)
            k += 1
        if failed_at is not None:
            for idx in au[failed_at + 1:]:
                nut = units[idx][0]
                if nut in HEADER_TYPES or is_slice(nut):
                    print(f"{clip}: NAL {idx} (type {nut}) not traced: packet {pkt} failed "
                          f"at unit {failed_at}", file=sys.stderr)


main()
