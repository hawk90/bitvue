#!/usr/bin/env python3
"""Rewrite one track's SimpleBlocks of a Matroska file into laced SimpleBlocks.

    relace_mkv.py <in.mkv> <out.mkv> <track number> <groups> [--no-default-duration]

<groups>: comma-separated lacing groups taken in order over the track's SimpleBlocks, each a
mode letter and a frame count: `n1` (no lacing), `x<k>` (Xiph), `e<k>` (EBML), `f<k>`
(fixed-size; the k frames must have one size). A group takes the timestamp and flags of its
first block (RFC 9559 10.3: a lace has one header); its other blocks are removed. A group never
spans two Clusters. Blocks past the last group are left as they are.

SeekHead, Cues and Void are dropped (their offsets would be stale), and so is the CRC-32 of each
rewritten element (Cluster, Tracks, TrackEntry); Segment and Cluster sizes
are rewritten as 8-byte VINTs. `--no-default-duration` drops the track's DefaultDuration, so
the frames after the first of a lace have no timestamp (ffmpeg leaves their PTS unset).

FFmpeg's Matroska muxer never laces video and mkvmerge is not required: this gives laced
clips whose packets ffprobe can then report as an independent oracle.
"""
import sys

SEGMENT, CLUSTER, TRACKS, TRACK_ENTRY = 0x18538067, 0x1F43B675, 0x1654AE6B, 0xAE
SIMPLE_BLOCK, TRACK_NUMBER, DEFAULT_DURATION = 0xA3, 0xD7, 0x23E383
DROPPED = {0x114D9B74, 0x1C53BB6B, 0xEC}  # SeekHead, Cues, Void
CRC32 = 0xBF  # stale in a rewritten element: dropped from those
UNKNOWN = -1


def read_id(d, p):
    b = d[p]
    n = next(i for i in range(4) if b & (0x80 >> i)) + 1
    return int.from_bytes(d[p : p + n], "big"), p + n


def read_vint(d, p):
    b = d[p]
    n = next(i for i in range(8) if b & (0x80 >> i)) + 1
    v = b & ((0x80 >> (n - 1)) - 1)
    for x in d[p + 1 : p + n]:
        v = (v << 8) | x
    return (UNKNOWN if v == (1 << (7 * n)) - 1 else v), p + n, n


def children(d, p, end):
    while p < end:
        eid, q = read_id(d, p)
        size, q, _ = read_vint(d, q)
        stop = end if size == UNKNOWN else q + size
        yield eid, d[p:q], q, stop
        p = stop


def vint(v, n=None):
    n = n or next(n for n in range(1, 9) if v < (1 << (7 * n)) - 1)
    return ((1 << (7 * n)) | v).to_bytes(n, "big")


def element(eid, payload, n=None):
    return eid.to_bytes((eid.bit_length() + 7) // 8, "big") + vint(len(payload), n) + payload


def ebml_signed(diff):
    n = next(n for n in range(1, 9) if abs(diff) < (1 << (7 * n - 1)) - 1)
    return vint(diff + (1 << (7 * n - 1)) - 1, n)


def lace(mode, blocks):
    """One SimpleBlock payload holding the frames of `blocks` (track, timecode, flags, frame)."""
    head, frames = blocks[0][0], [b[1] for b in blocks]
    if mode == "n":
        assert len(frames) == 1
        return head + frames[0]
    bits = {"x": 0x02, "f": 0x04, "e": 0x06}[mode]
    out = bytearray(head[:-1] + bytes([(head[-1] & ~0x06) | bits, len(frames) - 1]))
    if mode == "x":
        for f in frames[:-1]:
            out += b"\xff" * (len(f) // 255) + bytes([len(f) % 255])
    elif mode == "e":
        out += vint(len(frames[0]))
        for prev, f in zip(frames, frames[1:-1]):
            out += ebml_signed(len(f) - len(prev))
    else:
        assert len({len(f) for f in frames}) == 1, "fixed-size lacing needs equal frames"
    return bytes(out) + b"".join(frames)


def split_block(payload):
    _, p, _ = read_vint(payload, 0)
    assert payload[p + 2] & 0x06 == 0, "block is already laced"
    return payload[: p + 3], payload[p + 3 :]


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    src, dst, track, spec = args[0], args[1], int(args[2]), args[3]
    drop_dd = "--no-default-duration" in sys.argv
    groups = [(g[0], int(g[1:])) for g in spec.split(",")]
    d = open(src, "rb").read()
    out = bytearray()
    for eid, hdr, p, end in children(d, 0, len(d)):
        if eid != SEGMENT:
            out += d[p - len(hdr) : end]
            continue
        seg = bytearray()
        for cid, chdr, cp, cend in children(d, p, end):
            if cid in DROPPED:
                continue
            if cid == TRACKS and drop_dd:
                entries = b""
                for tid, thdr, tp, tend in children(d, cp, cend):
                    if tid != TRACK_ENTRY:
                        continue  # CRC-32
                    kids = list(children(d, tp, tend))
                    number = next(
                        int.from_bytes(d[kp:kend], "big")
                        for kid, _, kp, kend in kids
                        if kid == TRACK_NUMBER
                    )
                    body = b"".join(
                        d[kp - len(kh) : kend]
                        for kid, kh, kp, kend in kids
                        if kid != CRC32 and not (number == track and kid == DEFAULT_DURATION)
                    )
                    entries += element(tid, body)
                seg += element(TRACKS, entries)
                continue
            if cid != CLUSTER:
                seg += d[cp - len(chdr) : cend]
                continue
            # Laced blocks go where their group's first block was.
            items = []
            pending = None
            for bid, bhdr, bp, bend in children(d, cp, cend):
                if bid == CRC32:
                    continue
                raw = d[bp - len(bhdr) : bend]
                if bid == SIMPLE_BLOCK and read_vint(d, bp)[0] == track and groups:
                    if pending is None:
                        pending = [groups[0][0], groups[0][1], []]
                        items.append(pending)
                    pending[2].append(split_block(d[bp:bend]))
                    if len(pending[2]) == pending[1]:
                        groups.pop(0)
                        pending = None
                    continue
                items.append(raw)
            assert pending is None, "a group spans two clusters"
            body = b"".join(
                element(SIMPLE_BLOCK, lace(i[0], i[2])) if isinstance(i, list) else i
                for i in items
            )
            seg += element(CLUSTER, body, 8)
        out += element(SEGMENT, bytes(seg), 8)
    assert not groups, f"groups left over: {groups}"
    open(dst, "wb").write(out)


if __name__ == "__main__":
    main()
