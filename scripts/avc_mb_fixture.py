#!/usr/bin/env python3
"""FFmpeg's macroblock types and QPs of an H.264 clip as a test fixture (#1130).

usage: scripts/avc_mb_fixture.py <clip.h264> > crates/bitvue-avc/tests/fixtures/<clip stem>.mb

Runs FFmpeg's decoder with `-debug mb_type+qp` and keeps the macroblocks bitvue's overlay walk
decodes (the ignored `decoded_macroblocks` test of crates/bitvue-avc/tests/ffmpeg_mb_oracle_test.rs
lists them), so the fixture stays small. Output:

    pictures <access units in the stream>
    <picture, decode order> <FFmpeg picture type> <address>[-<last address>]:<type><partition>:<QP_Y> ...

(a run of consecutive addresses with the same type, partition and QP is one entry; addresses of
a field picture are in the field: FFmpeg prints the two fields of a frame as one picture, each
field's macroblock rows on every other row), then
`+<address>:...` for the macroblock after each decoded run, which the walk does not decode.

<type> and <partition> are FFmpeg's characters ('.' for a blank partition); QP_Y is FFmpeg's QP
minus QpBdOffsetY. FFmpeg prints pictures in output order: each is put back in decode order by
the byte position of its packet (ffprobe pkt_pos). The HEVC decoder of FFmpeg prints no
per-block data for `-debug`, so there is no HEVC counterpart.
"""
import os, re, subprocess, sys

clip = sys.argv[1]
name = os.path.basename(clip)
stem = name.rsplit(".", 1)[0]
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def run(*cmd, cwd=None):
    return subprocess.run(cmd, capture_output=True, text=True, cwd=cwd)


# The walk's decoded macroblocks per picture.
dump = run("cargo", "test", "-q", "-p", "bitvue-avc", "--test", "ffmpeg_mb_oracle_test",
           "--", "--ignored", "--exact", "decoded_macroblocks", "--nocapture", cwd=root).stdout
mask = {}
for line in dump.splitlines():
    f = line.split()
    if len(f) == 5 and f[0] == "MB" and f[1] == name:
        mask[int(f[2])] = ([int(a) for a in f[3].split(",")], f[4])

probe = ["ffprobe", "-v", "error", "-threads", "1", "-f", "h264"]
packets = [int(l.split(",")[1]) for l in
           run(*probe, "-show_entries", "packet=pos", "-of", "csv", clip).stdout.split()]
decode_index = {pos: k for k, pos in enumerate(packets)}
frames = [l.split(",") for l in
          run(*probe, "-show_entries", "frame=pkt_pos,pict_type", "-of", "csv=nk=1:p=0",
              clip).stdout.split()]
depth = int(run(*probe, "-show_entries", "stream=bits_per_raw_sample", "-of", "csv=p=0",
                clip).stdout.strip())
width_mbs = (int(run(*probe, "-show_entries", "stream=width", "-of", "csv=p=0",
                     clip).stdout.strip()) + 15) // 16
qp_offset = 6 * (depth - 8)

debug = run("ffmpeg", "-v", "debug", "-threads", "1", "-debug", "mb_type+qp", "-f", "h264",
            "-i", clip, "-f", "null", "-").stderr
# The decoder of the transcode is the last one to print a picture (avformat's stream probing
# runs another one first, which prints some pictures too).
decoder = [l.split("]", 1)[0] for l in debug.splitlines()
           if l.startswith("[h264") and "New frame, type: " in l][-1]
shown = []  # per output picture: (type, cells in raster order)
for line in debug.splitlines():
    if not line.startswith(decoder + "]"):
        continue
    body = line.split("] ", 1)[1]
    if body.startswith("New frame, type: "):
        shown.append((body[-1], []))
        continue
    m = re.match(r"\s*\d+ (.*)$", body)
    if shown and m and m.group(1).strip() and not re.fullmatch(r"[\d ]+", m.group(1)):
        row = m.group(1)
        shown[-1][1].extend(row[i:i + 5] for i in range(0, len(row.rstrip()), 5))

assert len(shown) == len(frames), (len(shown), len(frames))
by_picture = {}
for (ty, cells), (pos, pict_type) in zip(shown, frames):
    # pkt_pos, pict_type in ffprobe's field order.
    pos, pict_type = (pos, pict_type) if pos.isdigit() else (pict_type, pos)
    assert ty == pict_type, (ty, pict_type)
    by_picture[decode_index[int(pos)]] = (ty, cells)

print(f"# scripts/avc_mb_fixture.py {name}: FFmpeg -debug mb_type+qp, walk-decoded MBs only")
print(f"pictures {len(packets)}")
for pic in sorted(mask):
    addrs, parity = mask[pic]
    # The second field of a frame is the packet after the first; FFmpeg prints the frame once.
    ty, cells = by_picture[pic] if pic in by_picture else by_picture[pic - 1]
    if parity == "frame":
        frame_addr = lambda a: a
        field_mbs = len(cells)
    else:
        # A field's macroblock rows are every other row of the frame FFmpeg prints.
        bottom = parity == "bottom"
        frame_addr = lambda a: (2 * (a // width_mbs) + bottom) * width_mbs + a % width_mbs
        field_mbs = len(cells) // 2
    runs = []  # [first address, last address, type+partition, QP_Y], field addresses
    for addr in addrs:
        c = cells[frame_addr(addr)]
        tp, qp = c[2] + (c[3] if c[3] != " " else "."), int(c[:2]) - qp_offset
        if runs and runs[-1][1] == addr - 1 and runs[-1][2:] == [tp, qp]:
            runs[-1][1] = addr
        else:
            runs.append([addr, addr, tp, qp])
    # The macroblock after each decoded run, where the walk stopped: kept (marked '+') so that a
    # walk that reads one macroblock too many is compared with FFmpeg's type of it.
    decoded = set(addrs)
    stops = sorted({a + 1 for a in decoded if a + 1 < field_mbs and a + 1 not in decoded})
    for addr in stops:
        c = cells[frame_addr(addr)]
        runs.append([f"+{addr}", addr, c[2] + (c[3] if c[3] != " " else "."),
                     int(c[:2]) - qp_offset])
    label = lambda a, b: a if isinstance(a, str) else f"{a}" if a == b else f"{a}-{b}"
    print(pic, ty, " ".join(f"{label(a, b)}:{tp}:{qp}" for a, b, tp, qp in runs))
