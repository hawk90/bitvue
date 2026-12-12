#!/usr/bin/env python3
"""Give one picture of a CAVLC H.264 Annex B stream memory_management_control_operation 5.

    avc_insert_mmco5.py <in.h264> <out.h264> <picture>...

<picture>: decoding-order index of a reference P picture (0 = the first picture). In every
slice of it, adaptive_ref_pic_marking_mode_flag 0 becomes 1 followed by
memory_management_control_operation 5 and 0 (H.264 7.3.3.3). Up to the next IDR, frame_num of
every later picture is lowered by the mmco 5 picture's frame_num (mod MaxFrameNum), since that
picture counts as frame_num 0 afterwards (7.4.3) and gaps_in_frame_num_value_allowed_flag is 0,
and pic_order_cnt_lsb (POC type 0) by the mmco 5 picture's pic_order_cnt_lsb (mod
MaxPicOrderCntLsb), as an encoder restarting POC there would write it.

Bit positions come from `ffmpeg -bsf:v trace_headers` (FFmpeg must be on PATH). CAVLC only: the
slice data follows the header without alignment, so inserting bits keeps it valid (CABAC
slice data starts byte-aligned after cabac_alignment_one_bit).
"""
import re
import subprocess
import sys

from hevc_sps_inter_rps import escape, put_ue, to_bits, to_bytes, unescape


def trace(path):
    """Per slice NAL unit in file order: {field: (bit position, bits)}."""
    out = subprocess.run(
        ["ffmpeg", "-hide_banner", "-i", path, "-c", "copy", "-bsf:v", "trace_headers",
         "-f", "null", "-"],
        capture_output=True, text=True, check=True,
    ).stderr
    slices, cur = [], None
    for line in out.splitlines():
        if line.endswith("Slice Header"):
            cur = {}
            slices.append(cur)
            continue
        m = re.match(r"\[trace_headers @ \S+\] (\d+)\s+(\w+)\s+([01]+) = (-?\d+)", line)
        if m and cur is not None and m.group(2) not in cur:
            cur[m.group(2)] = (int(m.group(1)), m.group(3))
    return slices


def nal_ranges(data):
    starts, i = [], 0
    while True:
        i = data.find(b"\x00\x00\x01", i)
        if i < 0:
            break
        starts.append(i + 3)
        i += 3
    for k, s in enumerate(starts):
        e = starts[k + 1] - 3 if k + 1 < len(starts) else len(data)
        while k + 1 < len(starts) and e > s and data[e - 1] == 0:
            e -= 1
        yield data[s:e]


def set_bits(body, pos, width, value):
    body[pos:pos + width] = [(value >> (width - 1 - i)) & 1 for i in range(width)]


def main():
    src, dst = sys.argv[1], sys.argv[2]
    targets = {int(a) for a in sys.argv[3:]}
    data = open(src, "rb").read()
    slices = trace(src)
    out, k, pic = bytearray(), 0, -1
    shift, pic_shift, pic_fn = 0, 0, 0
    lsb_shift, pic_lsb_shift, pic_lsb = 0, 0, 0
    for nal in nal_ranges(data):
        nal_type = nal[0] & 0x1F
        if nal_type not in (1, 5):
            out += b"\x00\x00\x00\x01" + nal
            continue
        f = slices[k]
        k += 1
        fn_pos, fn_bits = f["frame_num"]
        fn = int(fn_bits, 2)
        if f["first_mb_in_slice"][1] == "1":  # ue(v) 0: a new picture
            if pic in targets:
                # the pictures after an mmco 5 one count from its frame_num and POC
                shift, lsb_shift = pic_fn, pic_lsb
            pic += 1
            if nal_type == 5:
                shift, lsb_shift = 0, 0
            pic_shift, pic_fn = shift, fn
            pic_lsb_shift = lsb_shift
            if "pic_order_cnt_lsb" in f:
                pic_lsb = int(f["pic_order_cnt_lsb"][1], 2)
        bits = to_bits(unescape(nal))
        last = len(bits) - 1 - bits[::-1].index(1)
        body = bits[:last]
        if pic in targets:
            assert nal[0] >> 5 != 0, "mmco 5 needs a reference picture"
            pos, flag = f["adaptive_ref_pic_marking_mode_flag"]
            assert flag == "0", "already adaptive"
            ins = [1]
            put_ue(ins, 5)
            put_ue(ins, 0)
            body = body[:pos] + ins + body[pos + 1:]
        set_bits(body, fn_pos, len(fn_bits), (fn - pic_shift) % (1 << len(fn_bits)))
        if "pic_order_cnt_lsb" in f:
            lsb_pos, lsb_bits = f["pic_order_cnt_lsb"]
            lsb = int(lsb_bits, 2)
            set_bits(body, lsb_pos, len(lsb_bits), (lsb - pic_lsb_shift) % (1 << len(lsb_bits)))
        new = body + [1]
        new += [0] * (-len(new) % 8)
        out += b"\x00\x00\x00\x01" + escape(to_bytes(new))
    open(dst, "wb").write(bytes(out))


if __name__ == "__main__":
    main()
