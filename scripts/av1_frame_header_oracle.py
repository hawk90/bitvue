#!/usr/bin/env python3
"""FFmpeg oracle for AV1 frame headers (#783).

Reads each IVF clip's frame headers with FFmpeg's `trace_headers` bitstream filter (an AV1
reader written independently of this repository) and prints, for every Frame / Frame Header OBU
in decode order, the header's length in bits and the syntax elements it codes that
`FrameHeader` keeps. `crates/bitvue-av1-codec/tests/frame_header_oracle.rs` reads the same clips
with `PacketHeaders` (the sidecar's path: full parser, reference state threaded) and compares.

One line per header: `<clip>\t<packet>\t<bits>\t<shape>\t<value> <value> ...`, where
`<bits>` is the header's length and `<shape>` names an earlier `shape\t<n>\t<name> <name> ...`
line listing the elements the values belong to, in order (most headers share a few shapes).
Elements are FFmpeg's names with the indices kept (`ref_frame_idx[3]`, `feature_value[2][0]`); a
run whose last index counts up is one name with a count, `ref_frame_idx[0]*7` for `[0]` to `[6]`.
Only the first `MAX_HEADERS` headers of a clip are written. An uncoded delta-Q
(`delta_coded = 0`) is written as the value 0. Elements `FrameHeader` does not keep are left
out (they still count in `bits`): the list is `SKIP` below. The output is
`crates/bitvue-av1-codec/tests/frame_header_oracle.txt`:

    scripts/av1_frame_header_oracle.py $(ls test_data/*.ivf | grep -v -e vp9 -e fuzz) \
        > crates/bitvue-av1-codec/tests/frame_header_oracle.txt
"""
import os
import re
import subprocess
import sys

# position, name, coded bits (empty for a derived value such as gm_params), value
FIELD = re.compile(r"(\d+)\s+(\S+)\s+([01]*) = (-?\d+)$")
HEADERS = ("Frame Header", "Frame")
# Sections of a Frame OBU after the header, and every other OBU.
OTHER = ("Sequence Header", "Temporal Delimiter", "Metadata", "Padding", "Redundant Frame Header",
         "Tile List", "Tile Group", "OBU header")
# Coded elements `FrameHeader` does not keep. They are still read, so `bits` covers them.
SKIP = re.compile(r"^(showable_frame|disable_cdf_update|frame_size_override_flag|"
                  r"frame_refs_short_signaling|render_and_frame_size_different|"
                  r"interpolation_filter|uniform_tile_spacing_flag|using_qmatrix|qm_[yuv]|"
                  r"diff_uv_delta|segmentation_update_data|update_ref_delta|update_mode_delta|"
                  r"loop_filter_delta_update|subexp_\w+|update_grain|film_grain_params_ref_idx|"
                  r"buffer_removal_time_present_flag|display_frame_id|current_frame_id|"
                  r"delta_frame_id_minus_1|ref_order_hint|found_ref|lr_unit_extra_shift|"
                  r"zero_bit|trailing_\w+|byte_alignment)(\[|$)")
DELTA_Q = re.compile(r"^(delta_q_[yuv]_[ad]c)\.(delta_coded|delta_q)$")


def headers(path):
    """`(packet, start, end, [(name, value)])` for every frame header, in decode order."""
    err = subprocess.run(
        ["ffmpeg", "-hide_banner", "-i", path, "-c", "copy", "-bsf:v", "trace_headers",
         "-f", "null", "-"],
        capture_output=True, text=True, check=True).stderr
    out, packet, current = [], -1, None
    for line in err.splitlines():
        line = re.sub(r"^\[trace_headers @ \w+\] ", "", line)
        if line.startswith("Packet:"):
            packet += 1
            current = None
        elif line in HEADERS:
            current = [packet, None, None, []]
            out.append(current)
        elif line in OTHER:
            current = None
        elif current is not None and (m := FIELD.match(line)):
            pos, name, coded, value = int(m.group(1)), m.group(2), m.group(3), int(m.group(4))
            if name == "zero_bit" or name.startswith("trailing_"):
                current = None  # byte_alignment() / trailing_bits(): the header is over
                continue
            if current[1] is None:
                current[1] = pos
            if coded:
                current[2] = pos + len(coded)
            if (d := DELTA_Q.match(name)):
                if d.group(2) == "delta_coded" and value == 1:
                    continue  # the value follows as `.delta_q`
                name, value = d.group(1), 0 if d.group(2) == "delta_coded" else value
            elif SKIP.match(name):
                continue
            current[3].append((name, value))
    return out


GM = re.compile(r"^gm_params\[(\d)\]\[(\d)\]$")
IDENTITY = [0, 0, 1 << 16, 0, 0, 1 << 16]


def inverse_recenter(r, v):
    if v > 2 * r:
        return v
    return r - ((v + 1) >> 1) if v & 1 else r + (v >> 1)


def global_param(raw, gm_type, idx, prev, allow_high_precision_mv):
    """Spec 5.9.25 `read_global_param` around the `decode_subexp` value FFmpeg prints."""
    abs_bits, prec_bits = 12, 15
    if idx < 2:
        if gm_type == 1:
            lost = 0 if allow_high_precision_mv else 1
            abs_bits, prec_bits = 9 - lost, 3 - lost
        else:
            abs_bits, prec_bits = 12, 6
    prec_diff = 16 - prec_bits
    diagonal = idx % 3 == 2
    mx = 1 << abs_bits
    r = (prev >> prec_diff) - ((1 << prec_bits) if diagonal else 0)
    # decode_signed_subexp_with_ref(-mx, mx + 1, r) (5.9.26/5.9.27)
    low, span, r = -mx, 2 * mx + 1, r + mx
    if (r << 1) <= span:
        x = inverse_recenter(r, raw)
    else:
        x = span - 1 - inverse_recenter(span - 1 - r, raw)
    return ((x + low) << prec_diff) + ((1 << 16) if diagonal else 0)


def recentre_global_motion(headers):
    """FFmpeg prints each `gm_params` element as the raw `decode_subexp` value. Turn them into the
    parameters (spec 5.9.24/5.9.25), recentred on `PrevGmParams`: the identity without a primary
    reference frame, else what that reference's slot saved (spec 7.20), replayed here over the
    eight slots. `force_integer_mv` of an intra frame is dropped: the spec sets it to 1 whatever
    was coded."""
    slots = [(None, [IDENTITY] * 8)] * 8  # (frame_type, gm_params) per slot
    for header in headers:
        fields = header[3]
        h = dict(fields)
        if h.get("show_existing_frame") == 1:
            held = slots[h["frame_to_show_map_idx"]]
            if held[0] == 0:
                slots = [held] * 8
            continue
        frame_type, show = h.get("frame_type", 0), h.get("show_frame", 1)
        refs = [h.get(f"ref_frame_idx[{i}]") for i in range(7)]
        primary = h.get("primary_ref_frame", 7)
        prev = [IDENTITY] * 8 if primary == 7 else slots[refs[primary]][1]
        params = [list(p) for p in [IDENTITY] * 8]
        for ref in range(1, 8):
            if not h.get(f"is_global[{ref}]"):
                continue
            gm_type = 2 if h.get(f"is_rot_zoom[{ref}]") else 1 if h.get(f"is_translation[{ref}]") \
                else 3
            order = [2, 3] + ([4, 5] if gm_type == 3 else []) if gm_type >= 2 else []
            for idx in order + [0, 1]:
                raw = h[f"gm_params[{ref}][{idx}]"]
                params[ref][idx] = global_param(raw, gm_type, idx, prev[ref][idx],
                                                h.get("allow_high_precision_mv", 0))
            if gm_type == 2:
                params[ref][4], params[ref][5] = -params[ref][3], params[ref][2]
        intra = frame_type in (0, 2)
        header[3] = [(n, params[int(m.group(1))][int(m.group(2))] if (m := GM.match(n)) else v)
                     for n, v in fields if not (intra and n == "force_integer_mv")]
        flags = h.get("refresh_frame_flags", 0xFF if frame_type == 0 and show else None)
        for s in range(8):
            if flags >> s & 1:
                slots[s] = (frame_type, params)
    return headers


MAX_HEADERS = 40
INDEX = re.compile(r"^(.*)\[(\d+)\]$")


def compact(fields):
    """The header's shape (its element names, a run `name[i]`, `name[i+1]`, ... of `c` elements
    as `name[i]*c`) and its values, in order."""
    shape, values = [], []
    for name, value in fields:
        m = INDEX.match(name)
        last = shape[-1] if shape else None
        if last and m and (prev := INDEX.match(last[0])) and prev.group(1) == m.group(1) \
                and int(prev.group(2)) + last[1] == int(m.group(2)):
            last[1] += 1
        else:
            shape.append([name, 1])
        values.append(value)
    return " ".join(n if c == 1 else f"{n}*{c}" for n, c in shape), values


def main():
    shapes = {}
    for path in sys.argv[1:]:
        for packet, start, end, fields in recentre_global_motion(headers(path))[:MAX_HEADERS]:
            shape, values = compact(fields)
            if shape not in shapes:
                shapes[shape] = len(shapes)
                print(f"shape\t{shapes[shape]}\t{shape}")
            text = " ".join(map(str, values))
            print(f"{os.path.basename(path)}\t{packet}\t{end - start}\t{shapes[shape]}\t{text}")


if __name__ == "__main__":
    main()
