#!/usr/bin/env python3
"""Reorder the slice NAL units inside each picture of an H.264 Annex B stream (arbitrary slice
order, H.264 7.4.3 / A.2.1: Baseline allows slices of a picture in any order).

    avc_reorder_slices.py <in.h264> <out.h264> <order>...
    avc_reorder_slices.py <in.mp4> <out.mp4> <order>...

The input must have its slices in increasing first_mb_in_slice order, one picture after
another, so a slice with first_mb_in_slice 0 starts a picture there (true of x264 output).
Picture k (decoding order) has its slice NAL units written in the order order[k % len], a
string of slice indices: with 0123 1230 2301 3012, picture 1 starts at its second slice and
its first_mb_in_slice 0 slice is last; with 0312 the first slice stays first. Non-VCL NAL units
stay where they are, before the picture's slices.

An MP4 (`ffmpeg -i in.h264 -c copy in.mp4`, 4-byte NAL unit lengths) has the slice NAL units
of each sample reordered in place: FFmpeg's H.264 parser splits a reordered Annex B stream into
pictures by first_mb_in_slice, the MP4 demuxer hands the decoder whole samples.
"""
import struct
import sys


def nal_units(data):
    """(start code + NAL unit bytes) of each NAL unit, in order."""
    starts = []
    i = 0
    while i + 3 <= len(data):
        if data[i] == 0 and data[i + 1] == 0 and data[i + 2] == 1:
            s = i - 1 if i > 0 and data[i - 1] == 0 else i
            starts.append((s, i + 3))
            i += 3
        else:
            i += 1
    return [data[s:(starts[k + 1][0] if k + 1 < len(starts) else len(data))]
            for k, (s, _) in enumerate(starts)]


def payload(unit):
    return unit[unit.index(b"\x00\x00\x01") + 3:]


def ue(bits, pos):
    zeros = 0
    while bits[pos + zeros] == "0":
        zeros += 1
    value = int(bits[pos + zeros:pos + 2 * zeros + 1], 2) - 1
    return value, pos + 2 * zeros + 1


def first_mb(unit):
    """first_mb_in_slice: the first ue(v) after the NAL unit header (no emulation prevention
    byte can fall inside it for the small values here)."""
    bits = "".join(f"{b:08b}" for b in payload(unit)[1:6])
    return ue(bits, 0)[0]


def mp4_samples(data):
    """(offset, size) of each sample of the first track (stsc / stsz / stco)."""
    tables = {}

    def walk(start, end):
        i = start
        while i < end:
            size, typ = struct.unpack(">I4s", data[i:i + 8])
            if typ in (b"moov", b"trak", b"mdia", b"minf", b"stbl"):
                walk(i + 8, i + size)
            elif typ in (b"stsc", b"stsz", b"stco") and typ not in tables:
                tables[typ] = data[i + 8:i + size]
            i += size

    walk(0, len(data))
    n = struct.unpack(">I", tables[b"stco"][4:8])[0]
    chunks = struct.unpack(f">{n}I", tables[b"stco"][8:8 + 4 * n])
    fixed, count = struct.unpack(">II", tables[b"stsz"][4:12])
    sizes = [fixed] * count if fixed else struct.unpack(f">{count}I", tables[b"stsz"][12:12 + 4 * count])
    n = struct.unpack(">I", tables[b"stsc"][4:8])[0]
    stsc = [struct.unpack(">III", tables[b"stsc"][8 + 12 * k:20 + 12 * k]) for k in range(n)]
    out, sample = [], 0
    for c, offset in enumerate(chunks, 1):
        per_chunk = [e[1] for e in stsc if e[0] <= c][-1]
        for _ in range(per_chunk):
            out.append((offset, sizes[sample]))
            offset += sizes[sample]
            sample += 1
    return out


def reorder_mp4(src, dst, orders):
    data = bytearray(open(src, "rb").read())
    for k, (offset, size) in enumerate(mp4_samples(bytes(data))):
        units, i = [], offset
        while i < offset + size:
            n = struct.unpack(">I", data[i:i + 4])[0]
            units.append(bytes(data[i:i + 4 + n]))
            i += 4 + n
        vcl = [j for j, u in enumerate(units) if u[4] & 0x1F in (1, 5)]
        order = [int(c) for c in orders[k % len(orders)]]
        assert sorted(order) == list(range(len(vcl))), (order, len(vcl))
        slices = [units[j] for j in vcl]
        for slot, j in zip(vcl, order):
            units[slot] = slices[j]
        data[offset:offset + size] = b"".join(units)
    open(dst, "wb").write(data)


def main():
    src, dst, *orders = sys.argv[1:]
    orders = orders or ["0"]
    if src.endswith(".mp4"):
        reorder_mp4(src, dst, orders)
        return
    units = nal_units(open(src, "rb").read())
    out, picture, index = [], [], 0

    def flush():
        nonlocal picture, index
        if picture:
            order = [int(c) for c in orders[index % len(orders)]]
            assert sorted(order) == list(range(len(picture))), (order, len(picture))
            out.extend(picture[i] for i in order)
            picture, index = [], index + 1

    for unit in units:
        nal_type = payload(unit)[0] & 0x1F
        if nal_type in (1, 5):
            if first_mb(unit) == 0:
                flush()
            picture.append(unit)
        else:
            flush()
            out.append(unit)
    flush()
    open(dst, "wb").write(b"".join(out))


if __name__ == "__main__":
    main()
