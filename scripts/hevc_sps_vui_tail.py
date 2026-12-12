#!/usr/bin/env python3
"""Replace the tail of every SPS in an HEVC Annex B stream with bitstream_restriction() and every
sps_extension() kind FFmpeg reads (H.265 E.2.1, 7.3.2.2.1-7.3.2.2.3, F.7.3.2.2.4).

    hevc_sps_vui_tail.py <in.hevc> <out.hevc> <bitstream_restriction_flag_bit>

<bitstream_restriction_flag_bit>: bit position in the SPS NAL unit (2-byte header included, as
`ffmpeg -bsf:v trace_headers` prints it) of bitstream_restriction_flag. Everything from there to
the rbsp_trailing_bits() is replaced by tail() below. The SPS must be 4:2:0 8-bit (the palette
predictor initializers are 3 components of 8 bits). The pictures are not meant to decode the same
(the range / SCC tools change the slice data semantics); the clip is a header-syntax oracle only.
"""
import sys

from hevc_sps_inter_rps import escape, put_ue, to_bits, to_bytes, unescape


def tail():
    out = []
    # bitstream_restriction_flag = 1
    out += [1]
    # tiles_fixed_structure_flag, motion_vectors_over_pic_boundaries_flag,
    # restricted_ref_pic_lists_flag
    out += [0, 1, 1]
    put_ue(out, 5)  # min_spatial_segmentation_idc
    put_ue(out, 2)  # max_bytes_per_pic_denom
    put_ue(out, 1)  # max_bits_per_min_cu_denom
    put_ue(out, 15)  # log2_max_mv_length_horizontal
    put_ue(out, 7)  # log2_max_mv_length_vertical
    # sps_extension_present_flag
    out += [1]
    # sps_range_extension_flag, sps_multilayer_extension_flag, sps_3d_extension_flag (0: FFmpeg
    # 9.1 does not read sps_3d_extension()), sps_scc_extension_flag, sps_extension_4bits (0b1010)
    out += [1, 1, 0, 1, 1, 0, 1, 0]
    # sps_range_extension(): the nine flags
    out += [1, 0, 1, 0, 0, 1, 1, 0, 1]
    # sps_multilayer_extension(): inter_view_mv_vert_constraint_flag
    out += [1]
    # sps_scc_extension(): sps_curr_pic_ref_enabled_flag, palette_mode_enabled_flag
    out += [1, 1]
    put_ue(out, 4)  # palette_max_size
    put_ue(out, 3)  # delta_palette_max_predictor_size
    out += [1]  # sps_palette_predictor_initializers_present_flag
    put_ue(out, 1)  # sps_num_palette_predictor_initializers_minus1: 2 entries
    for comp in ((16, 200), (128, 64), (128, 255)):
        for v in comp:
            out += [(v >> (7 - i)) & 1 for i in range(8)]
    out += [0, 1]  # motion_vector_resolution_control_idc = 1
    out += [1]  # intra_boundary_filtering_disabled_flag
    # sps_extension_data_flag
    out += [1, 0, 1]
    return out


def rewrite_sps(nal, pos):
    rbsp = to_bits(unescape(nal))
    new = rbsp[:pos] + tail() + [1]
    new += [0] * (-len(new) % 8)
    return escape(to_bytes(new))


def main():
    src, dst, pos = sys.argv[1], sys.argv[2], int(sys.argv[3])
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
        out += rewrite_sps(nal, pos) if (nal[0] >> 1) & 0x3F == 33 else nal
    open(dst, "wb").write(bytes(out))


if __name__ == "__main__":
    main()
