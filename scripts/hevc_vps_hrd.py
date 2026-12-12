#!/usr/bin/env python3
"""Replace the tail of every VPS in an HEVC Annex B stream with four layer sets and timing
information carrying one hrd_parameters() per layer set (H.265 7.3.2.1, E.2.2, E.2.3).

    hevc_vps_hrd.py <in.hevc> <out.hevc> <vps_num_layer_sets_minus1_bit>

<vps_num_layer_sets_minus1_bit>: bit position in the VPS NAL unit (2-byte header included, as
`ffmpeg -bsf:v trace_headers` prints it) of vps_num_layer_sets_minus1. Everything from there to
the rbsp_trailing_bits() is replaced by tail() below. The VPS must have vps_max_layer_id 0 and
vps_max_sub_layers_minus1 1 (two sub-layers per hrd_parameters()).

The four HRDs: 0 NAL + VCL HRD with sub-picture parameters, 2 CPBs on sub-layer 0; 1 NAL HRD
only; 2 common information with neither HRD; 3 cprms_present_flag 0, which takes the common
information of HRD 2 (7.4.3.1). FFmpeg 9.1 infers the flags of a cprms_present_flag 0 HRD as 0
instead of taking them from the HRD before; with HRD 2's flags 0 both readings agree.
"""
import sys

from hevc_sps_inter_rps import escape, put_ue, to_bits, to_bytes, unescape


def u(out, n, v):
    out += [(v >> (n - 1 - i)) & 1 for i in range(n)]


def cpbs(out, specs, sub_pic):
    for bit_rate, cpb_size, cpb_du, bit_rate_du, cbr in specs:
        put_ue(out, bit_rate)
        put_ue(out, cpb_size)
        if sub_pic:
            put_ue(out, cpb_du)
            put_ue(out, bit_rate_du)
        out += [cbr]


def tail():
    out = []
    put_ue(out, 3)  # vps_num_layer_sets_minus1
    out += [1, 1, 1]  # layer_id_included_flag[1..3][0]
    out += [1]  # vps_timing_info_present_flag
    u(out, 32, 1001)  # vps_num_units_in_tick
    u(out, 32, 30000)  # vps_time_scale
    out += [1]  # vps_poc_proportional_to_timing_flag
    put_ue(out, 0)  # vps_num_ticks_poc_diff_one_minus1
    put_ue(out, 4)  # vps_num_hrd_parameters

    # HRD 0: hrd_layer_set_idx 0, cprms_present_flag inferred 1
    put_ue(out, 0)
    out += [1, 1, 1]  # nal, vcl, sub_pic_hrd_params_present_flag
    u(out, 8, 23)  # tick_divisor_minus2
    u(out, 5, 7)  # du_cpb_removal_delay_increment_length_minus1
    out += [1]  # sub_pic_cpb_params_in_pic_timing_sei_flag
    u(out, 5, 9)  # dpb_output_delay_du_length_minus1
    u(out, 4, 2)  # bit_rate_scale
    u(out, 4, 3)  # cpb_size_scale
    u(out, 4, 4)  # cpb_size_du_scale
    u(out, 5, 22)  # initial_cpb_removal_delay_length_minus1
    u(out, 5, 21)  # au_cpb_removal_delay_length_minus1
    u(out, 5, 20)  # dpb_output_delay_length_minus1
    # sub-layer 0: fixed_pic_rate_general_flag 1, elemental_duration_in_tc_minus1 0,
    # cpb_cnt_minus1 1
    out += [1]
    put_ue(out, 0)
    put_ue(out, 1)
    cpbs(out, [(999, 7999, 299, 1, 0), (4999, 1999, 0, 399, 1)], True)  # NAL
    cpbs(out, [(888, 1888, 288, 388, 1), (889, 1887, 287, 389, 0)], True)  # VCL
    # sub-layer 1: fixed_pic_rate_general_flag 0, fixed_pic_rate_within_cvs_flag 0,
    # low_delay_hrd_flag 1 (cpb_cnt_minus1 inferred 0)
    out += [0, 0, 1]
    cpbs(out, [(10, 20, 30, 40, 1)], True)
    cpbs(out, [(11, 21, 31, 41, 0)], True)

    # HRD 1: hrd_layer_set_idx 1, cprms_present_flag 1, NAL HRD only
    put_ue(out, 1)
    out += [1]
    out += [1, 0, 0]
    u(out, 4, 5)
    u(out, 4, 6)
    u(out, 5, 1)
    u(out, 5, 2)
    u(out, 5, 3)
    # sub-layer 0: fixed 0, within_cvs 1, elemental_duration_in_tc_minus1 2047 (low_delay_hrd_flag
    # not read, inferred 0), cpb_cnt_minus1 0
    out += [0, 1]
    put_ue(out, 2047)
    put_ue(out, 0)
    cpbs(out, [(123, 456, 0, 0, 1)], False)
    # sub-layer 1: fixed_pic_rate_general_flag 1, elemental_duration_in_tc_minus1 5,
    # low_delay_hrd_flag not read (inferred 0), cpb_cnt_minus1 31
    out += [1]
    put_ue(out, 5)
    put_ue(out, 31)
    cpbs(out, [(k, 1000 - k, 0, 0, k & 1) for k in range(32)], False)

    # HRD 2: hrd_layer_set_idx 2, cprms_present_flag 1, neither HRD
    put_ue(out, 2)
    out += [1]
    out += [0, 0]
    out += [1]  # sub-layer 0: fixed_pic_rate_general_flag 1
    put_ue(out, 0)
    put_ue(out, 0)
    out += [0, 0, 1]  # sub-layer 1: low delay

    # HRD 3: hrd_layer_set_idx 3, cprms_present_flag 0
    put_ue(out, 3)
    out += [0]
    # sub-layer 0: fixed 0, within_cvs 1, elemental_duration_in_tc_minus1 1, cpb_cnt_minus1 2
    out += [0, 1]
    put_ue(out, 1)
    put_ue(out, 2)
    out += [0, 0, 0]  # sub-layer 1: not fixed, low_delay 0
    put_ue(out, 3)

    out += [0]  # vps_extension_flag
    return out


def rewrite_vps(nal, pos):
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
        out += rewrite_vps(nal, pos) if (nal[0] >> 1) & 0x3F == 32 else nal
    open(dst, "wb").write(bytes(out))


if __name__ == "__main__":
    main()
