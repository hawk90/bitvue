#!/usr/bin/env python3
"""Turns segmentation on in CodedLossless inter frames of an AV1 IVF without re-encoding, with
per-segment SEG_LVL_ALT_Q data that encoders do not write (#988): every segment reaching qindex 0
through a negative ALT_Q on a base_q_idx above 0, or base_q_idx 0 with unused segments whose
qindex is above 0. libaom and SVT-AV1 keep segment qindex 0 and base_q_idx 0 apart.

A patched frame without segmentation must be an aomenc `--lossless=1` inter frame with
primary_ref_frame other than PRIMARY_REF_NONE, 3 planes and separate_uv_delta_q 0. Its single bit
segmentation_enabled = 0 becomes segmentation_enabled = 1, segmentation_update_map = 0 (segment
ids come from the reference frame, which had none: every block stays in segment 0),
segmentation_update_data = 1 and the feature data; then, as spec 5.9.2 orders them,
delta_q_present = 0 when base_q_idx > 0, and when the new frame is not CodedLossless the
loop_filter_params (levels 0), cdef_params (cdef_bits 0, strengths 0), lr_params (RESTORE_NONE)
and tx_mode_select = 0 that a CodedLossless frame leaves out. With segment 0 kept lossless every
block decodes as before: dav1d decodes the patched clip to the original pixels. The inserted bits
must be a multiple of 8 so that the tile data keeps its byte alignment; the script checks this.

A key frame of an aomenc lossless `--aq-mode=1` clip already codes segmentation (every segment's
ALT_Q 0, blocks in several segments). The script keeps its features and changes the ALT_Q data
given; segments that become lossy then change how their blocks decode, which the encoder did not
write for: such a clip is only a syntax oracle (dav1d and the parser read the same symbols until
the tile data runs out), not a stream that decodes to a picture.

Usage: patch_av1_segment_lossless.py in.ivf out.ivf SPEC...
SPEC is FRAME:POS:BASE:Q0/Q1/../Q7[:LF0/../LF7]: FRAME counts OBU_FRAMEs in file order from 0,
POS is the payload bit of base_q_idx (FFmpeg `-bsf:v trace_headers` position minus the OBU header
and obu_size bits), BASE the new base_q_idx, Qn segment n's ALT_Q data (`x`: unchanged, off if there was no
segmentation) and
LFn its SEG_LVL_ALT_LF_Y_V data (`x`: unchanged; only to reach a whole number of bytes: it has no
effect in a CodedLossless frame, where the loop filter is off, nor at level 0 when negative)."""
import struct
import sys


def leb128(v):
    out = bytearray()
    while True:
        b, v = v & 0x7F, v >> 7
        out.append(b | (0x80 if v else 0))
        if not v:
            return bytes(out)


def read_leb128(b, i):
    v = shift = 0
    while True:
        x = b[i]
        i += 1
        v |= (x & 0x7F) << shift
        shift += 7
        if not x & 0x80:
            return v, i


def su(value, n):
    return f"{value & ((1 << n) - 1):0{n}b}"


def parse_list(text):
    return [None if v == "x" else int(v) for v in text.split("/")]


FEATURE_BITS = [9, 7, 7, 7, 7, 3, 0, 0]  # su(1 + 8), su(1 + 6) x 4, f(3), -, -


def patch(payload, pos, base, alt_q, alt_lf):
    bits = "".join(f"{b:08b}" for b in payload)
    # base_q_idx 0, three delta_coded flags and using_qmatrix 0
    assert bits[pos : pos + 12] == "0" * 12, "not a lossless frame at pos"
    if bits[pos + 12] == "0":
        # no segmentation: add it, without a map update
        seg_old_end = pos + 13
        seg = "101"  # segmentation_enabled, segmentation_update_map = 0, segmentation_update_data
        enabled = [[False] * 8 for _ in range(8)]
        values = [[None] * 8 for _ in range(8)]
    else:
        # a key frame's segmentation (update_map and update_data implied): keep its features
        i = pos + 13
        seg = "1"
        enabled = [[False] * 8 for _ in range(8)]
        values = [[None] * 8 for _ in range(8)]
        for s in range(8):
            for feature in range(8):
                enabled[s][feature] = bits[i] == "1"
                i += 1
                if enabled[s][feature]:
                    values[s][feature] = bits[i : i + FEATURE_BITS[feature]]
                    i += FEATURE_BITS[feature]
        seg_old_end = i
    for s in range(8):
        if alt_q[s] is not None:
            enabled[s][0], values[s][0] = True, su(alt_q[s], 9)
        if alt_lf[s] is not None:
            enabled[s][1], values[s][1] = True, su(alt_lf[s], 7)
        for feature in range(8):
            seg += "1" + values[s][feature] if enabled[s][feature] else "0"
    alt_q_data = [int(v[0], 2) - (512 if v[0][0] == "1" else 0) if v[0] else None for v in values]
    qindex = [base if q is None else min(max(base + q, 0), 255) for q in alt_q_data]
    coded_lossless = all(q == 0 for q in qindex)
    tail = "0" if base > 0 else ""  # delta_q_present
    if not coded_lossless:
        tail += "0" * 16  # loop_filter_level[0..1], sharpness, loop_filter_delta_enabled
        tail += "0" * 16  # cdef_damping_minus_3, cdef_bits, the strengths of the one set
        tail += "0" * 6  # lr_type for the three planes
        tail += "0"  # tx_mode_select
    inserted = len(seg) + len(tail) - (seg_old_end - pos - 12)
    assert inserted % 8 == 0, f"{inserted} bits inserted, not whole bytes"
    bits = bits[:pos] + f"{base:08b}" + bits[pos + 8 : pos + 12] + seg + tail + bits[seg_old_end:]
    print(f"pos {pos}: base {base} qindex {qindex} CodedLossless {int(coded_lossless)}")
    return bytes(int(bits[n : n + 8], 2) for n in range(0, len(bits), 8))


src, dst = sys.argv[1], sys.argv[2]
specs = {}
for arg in sys.argv[3:]:
    parts = arg.split(":")
    alt_lf = parse_list(parts[4]) if len(parts) > 4 else [None] * 8
    specs[int(parts[0])] = (int(parts[1]), int(parts[2]), parse_list(parts[3]), alt_lf)

data = open(src, "rb").read()
out = bytearray(data[:32])
i = 32
frame = 0
while i < len(data):
    size = struct.unpack("<I", data[i : i + 4])[0]
    packet = data[i + 12 : i + 12 + size]
    new = bytearray()
    j = 0
    while j < len(packet):
        obu_type = packet[j] >> 3 & 15
        k = j + 1 + (packet[j] >> 2 & 1)
        obu_size, start = read_leb128(packet, k)
        payload = packet[start : start + obu_size]
        if obu_type == 6:  # OBU_FRAME
            if frame in specs:
                payload = patch(payload, *specs.pop(frame))
            frame += 1
        new += packet[j:k] + leb128(len(payload)) + payload
        j = start + obu_size
    out += struct.pack("<I", len(new)) + data[i + 4 : i + 12] + new
    i += 12 + size
assert not specs, f"no OBU_FRAME {sorted(specs)}"
open(dst, "wb").write(bytes(out))
