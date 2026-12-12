#!/usr/bin/env python3
"""Rewrite the short-term RPS sets of every SPS in an HEVC Annex B stream with inter RPS prediction.

    hevc_sps_inter_rps.py <in.hevc> <out.hevc> <first_rps_bit> <end_rps_bit>

<first_rps_bit> / <end_rps_bit>: bit positions in the SPS NAL unit (2-byte header included, as
`ffmpeg -bsf:v trace_headers` prints them) of the first st_ref_pic_set() and of the syntax element
right after the last one (long_term_ref_pics_present_flag). Every set must be explicit
(inter_ref_pic_set_prediction_flag 0). Set i > 0 is rewritten as a prediction from set i - 1
(H.265 7.3.7, derivation 7-61 / 7-62) when some deltaRps reproduces it exactly, otherwise kept.
The decoded pictures must not change: compare `ffmpeg -f md5` of the input and the output.
"""
import sys


def ue(bits, pos):
    zeros = 0
    while bits[pos] == 0:
        zeros += 1
        pos += 1
    pos += 1
    val = 0
    for _ in range(zeros):
        val = (val << 1) | bits[pos]
        pos += 1
    return (1 << zeros) - 1 + val, pos


def put_ue(out, v):
    code = v + 1
    n = code.bit_length()
    out.extend([0] * (n - 1))
    out.extend((code >> i) & 1 for i in range(n - 1, -1, -1))


def read_sets(bits, pos, end):
    sets = []
    while pos < end:
        if sets:
            assert bits[pos] == 0, "inter-predicted set in the input"
            pos += 1
        neg, pos = ue(bits, pos)
        posn, pos = ue(bits, pos)
        s0, s1, poc = [], [], 0
        for _ in range(neg):
            d, pos = ue(bits, pos)
            poc -= d + 1
            s0.append((poc, bits[pos]))
            pos += 1
        poc = 0
        for _ in range(posn):
            d, pos = ue(bits, pos)
            poc += d + 1
            s1.append((poc, bits[pos]))
            pos += 1
        sets.append((s0, s1))
    assert pos == end, (pos, end)
    return sets


def predict(ref, target, delta):
    """(used_by_curr_pic_flag, use_delta_flag) per ref entry j in 0..=NumDeltaPocs, or None."""
    ref_pocs = [p for p, _ in ref[0]] + [p for p, _ in ref[1]] + [0]
    want = {p: u for p, u in target[0] + target[1]}
    flags, got = [], {}
    for p in ref_pocs:
        d = p + delta
        if d in want and d != 0:
            flags.append((want[d], 1))
            got[d] = want[d]
        else:
            flags.append((0, 0))
    if got != want:
        return None
    return flags


def write_explicit(out, s):
    put_ue(out, len(s[0]))
    put_ue(out, len(s[1]))
    prev = 0
    for p, u in s[0]:
        put_ue(out, prev - p - 1)
        out.append(u)
        prev = p
    prev = 0
    for p, u in s[1]:
        put_ue(out, p - prev - 1)
        out.append(u)
        prev = p


def rewrite(sets):
    out = []
    for i, s in enumerate(sets):
        found = None
        if i > 0:
            for mag in range(1, 17):
                for delta in (mag, -mag):
                    flags = predict(sets[i - 1], s, delta)
                    if flags is not None:
                        found = (delta, flags)
                        break
                if found:
                    break
            out.append(1 if found else 0)
        if found:
            delta, flags = found
            out.append(1 if delta < 0 else 0)
            put_ue(out, abs(delta) - 1)
            for used, use_delta in flags:
                out.append(used)
                if not used:
                    out.append(use_delta)
        else:
            write_explicit(out, s)
    return out


def unescape(b):
    out, zeros = bytearray(), 0
    for x in b:
        if zeros >= 2 and x == 3:
            zeros = 0
            continue
        out.append(x)
        zeros = zeros + 1 if x == 0 else 0
    return bytes(out)


def escape(b):
    out, zeros = bytearray(), 0
    for x in b:
        if zeros >= 2 and x <= 3:
            out.append(3)
            zeros = 0
        out.append(x)
        zeros = zeros + 1 if x == 0 else 0
    return bytes(out)


def to_bits(b):
    return [(x >> (7 - i)) & 1 for x in b for i in range(8)]


def to_bytes(bits):
    return bytes(
        sum(bits[i + k] << (7 - k) for k in range(8)) for i in range(0, len(bits), 8)
    )


def rewrite_sps(nal, first, end):
    rbsp = to_bits(unescape(nal))
    # drop rbsp_trailing_bits: the last 1 and the zeros after it
    last = len(rbsp) - 1 - rbsp[::-1].index(1)
    body = rbsp[:last]
    sets = read_sets(body, first, end)
    new = body[:first] + rewrite(sets) + body[end:] + [1]
    new += [0] * (-len(new) % 8)
    return escape(to_bytes(new))


def main():
    src, dst, first, end = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
    data = open(src, "rb").read()
    starts = []
    i = 0
    while True:
        i = data.find(b"\x00\x00\x01", i)
        if i < 0:
            break
        starts.append(i + 3)
        i += 3
    out = bytearray()
    for k, s in enumerate(starts):
        e = starts[k + 1] - 3 if k + 1 < len(starts) else len(data)
        while k + 1 < len(starts) and e > s and data[e - 1] == 0:
            e -= 1
        nal = data[s:e]
        out += b"\x00\x00\x00\x01"
        out += rewrite_sps(nal, first, end) if (nal[0] >> 1) & 0x3F == 33 else nal
    open(dst, "wb").write(bytes(out))


if __name__ == "__main__":
    main()
