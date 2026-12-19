#!/usr/bin/env python3
"""Macroblock row sizes of a VC-3 / DNxHD clip that FFmpeg's decoder confirms, as a test fixture
(#1133).

usage: scripts/vc3_row_fixture.py <clip.dnxhd> > crates/bitvue-vc3/tests/fixtures/<clip stem>.rows

FFmpeg exposes neither the macroblock scan index table nor per-macroblock data of a DNxHD frame
(`-debug`, side data and `trace_headers` give nothing). It does read each row from
`header size + mb_scan_index[row]`, so the row boundaries can be checked by relocation: each
frame is rebuilt with its rows' byte spans in reverse order and the scan index table rewritten
to match (same frame size, padding, trailer). FFmpeg must decode it to exactly the same pictures,
and a control rebuilt with every inner boundary moved 4 bytes must decode differently. A span
that cut a row short, or ran into the next row, would change the picture.

The span of row r is from its start to row r + 1's start; the last row's runs to the 4-byte
trailer `60 0D C0 DE` that ends the frame. Output, one line per frame:

    frame <byte offset> <bytes of row 0> <bytes of row 1> ...

Only progressive frames of the CIDs below are handled.
"""
import os, subprocess, sys

# FFmpeg dnxhddata.c: DNxHR bytes per macroblock (x/255), DNxHD frame sizes.
HR_SCALE = {1270: 57344, 1271: 28672, 1272: 28672, 1273: 18944, 1274: 5888}
HD_SIZE = {1235: 917504, 1237: 606208, 1238: 917504, 1250: 458752, 1251: 458752,
           1252: 303104, 1253: 188416, 1256: 1835008, 1258: 212992, 1259: 417792}
TRAILER = bytes([0x60, 0x0D, 0xC0, 0xDE])

clip = sys.argv[1]
data = open(clip, "rb").read()
pix_fmt = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=pix_fmt", "-of",
                          "csv=p=0", clip], capture_output=True, text=True).stdout.strip()


def be(b, at, n):
    return int.from_bytes(b[at:at + n], "big")


def decode(frame):
    r = subprocess.run(["ffmpeg", "-v", "error", "-threads", "1", "-f", "dnxhd", "-i", "-", "-f",
                        "rawvideo", "-pix_fmt", pix_fmt, "-"], input=frame, capture_output=True)
    return r.stdout


def relocate(frame, header_size, starts):
    """`frame` with the spans between `starts` (rows, then the trailer) in reverse order."""
    rows = len(starts) - 1
    payload, index = b"", [0] * rows
    for r in reversed(range(rows)):
        index[r] = len(payload)
        payload += frame[starts[r]:starts[r + 1]]
    out = bytearray(frame[:header_size]) + payload
    for r in range(rows):
        out[0x170 + 4 * r:0x174 + 4 * r] = index[r].to_bytes(4, "big")
    out += bytes(len(frame) - 4 - len(out)) + frame[-4:]
    assert len(out) == len(frame)
    return bytes(out)


pos = 0
while pos + 0x280 <= len(data):
    h = data[pos:]
    assert h[5] & 2 == 0, "interlaced frames are not handled"
    cid = be(h, 0x28, 4)
    alpf, spl = be(h, 0x18, 2), be(h, 0x1A, 2)
    if cid in HR_SCALE:
        mbs = ((alpf + 15) // 16) * ((spl + 15) // 16)
        size = max(8192, (mbs * HR_SCALE[cid] // 255 + 2048) // 4096 * 4096)
    else:
        size = HD_SIZE[cid]
    frame = data[pos:pos + size]
    assert frame[-4:] == TRAILER, f"no trailer at frame {pos}"
    mb_height = be(h, 0x16C, 2)
    header_size = 0x280 if mb_height <= 68 else 0x170 + 4 * mb_height
    starts = [header_size + be(h, 0x170 + 4 * r, 4) for r in range(mb_height)] + [size - 4]
    clean = decode(frame)
    assert clean, f"FFmpeg does not decode frame {pos}"
    assert decode(relocate(frame, header_size, starts)) == clean, f"frame {pos}: relocated rows differ"
    moved = [starts[0]] + [s + 4 for s in starts[1:-1]] + [starts[-1]]
    assert decode(relocate(frame, header_size, moved)) != clean, f"frame {pos}: control decodes the same"
    sizes = [starts[r + 1] - starts[r] for r in range(mb_height)]
    print("frame", pos, *sizes)
    pos += size
