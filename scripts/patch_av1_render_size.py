#!/usr/bin/env python3
"""Codes a render size on the first frame of an AV1 IVF without re-encoding: sets
render_and_frame_size_different at bit `pos` of the first packet's OBU_FRAME header and inserts
render_width_minus_1 / render_height_minus_1 (16 bits each) after it. 32 bits are 4 bytes, so the
header's byte_alignment and the tile data after it do not move relative to each other; the OBU
size and the IVF packet size grow by 4. aomenc has no option for it.

Find `pos` by trying each bit: the right one decodes (dav1d) to the original pixels with the new
render size in dav1d's Y4M `A` field.

Usage: patch_av1_render_size.py in.ivf out.ivf pos width height"""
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


src, dst = sys.argv[1], sys.argv[2]
pos, width, height = (int(a) for a in sys.argv[3:6])
data = open(src, "rb").read()
header, rest = data[:32], data[32:]
size = struct.unpack("<I", rest[:4])[0]
packet = rest[12 : 12 + size]

out = bytearray()
i = 0
patched = False
while i < len(packet):
    obu_type = packet[i] >> 3 & 15
    has_extension = packet[i] >> 2 & 1
    j = i + 1 + has_extension
    obu_size, k = read_leb128(packet, j)
    payload = packet[k : k + obu_size]
    if obu_type == 6 and not patched:  # OBU_FRAME
        bits = "".join(f"{b:08b}" for b in payload)
        assert bits[pos] == "0", "render_and_frame_size_different must be 0 at pos"
        bits = bits[:pos] + "1" + f"{width - 1:016b}" + f"{height - 1:016b}" + bits[pos + 1 :]
        payload = bytes(int(bits[n : n + 8], 2) for n in range(0, len(bits), 8))
        patched = True
    out += packet[i:j] + leb128(len(payload)) + payload
    i = k + obu_size
assert patched, "no OBU_FRAME in the first packet"

out = bytes(out)
open(dst, "wb").write(header + struct.pack("<I", len(out)) + rest[4:12] + out + rest[12 + size :])
