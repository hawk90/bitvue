#!/usr/bin/env python3
"""The H.264 reference decoder's (JM) syntax-element trace of a CAVLC clip as a compact
per-macroblock test fixture (#1105).

usage: scripts/avc_jm_trace_fixture.py <ldecod> <clip.h264> > crates/bitvue-avc/tests/fixtures/<clip stem>.jm

<ldecod> is JM's decoder built with tracing (CMake `-DENABLE_TRACING=ON`, or `#define TRACE 1` in
ldecod's defines.h); it writes trace_dec.txt into its working directory, which is a temporary
directory here. JM itself is not part of the repository. JM's trace prints the codewords of
coeff_token, level, total_zeros and run_before, not their values, so ldecod needs this patch,
which traces, after each residual block, the values read_coeff_4x4_CAVLC() decoded:

    --- a/source/app/ldecod/read_comp_cavlc.c   (in read_coeff_4x4_CAVLC and
    +++ b/source/app/ldecod/read_comp_cavlc.c    read_coeff_4x4_CAVLC_444)
       } // if numcoeff
    +#if TRACE
    +  if (numcoeff)
    +  {
    +    fprintf(p_Dec->p_trace, "#coeffs %s", type);
    +    for (k = numcoeff - 1; k >= 0; k--)
    +      fprintf(p_Dec->p_trace, " %d", levarr[k]);
    +    fprintf(p_Dec->p_trace, " totzeros %d runs", totzeros);
    +    for (k = numcoeff - 1; k >= 0; k--)
    +      fprintf(p_Dec->p_trace, " %d", runarr[k]);
    +    fprintf(p_Dec->p_trace, "\\n");
    +  }
    +#endif

One line per macroblock JM parsed, in decoding order:

    <slice> <address> <bit offset> <element> ...

<slice> counts slice NAL units from 0 in stream order. <bit offset> is the position of the
macroblock's first syntax element (mb_skip_run or mb_type) in the slice's RBSP, counted from the
start of slice_data() (JM's trace counts bits over the whole stream and reads the next picture's
first slice header before it parses the macroblocks of the current picture, so the slice header
is no fixed point); '-' for a skipped macroblock whose mb_skip_run was read at an earlier
address. JM's macroblock headers number slices within the picture: the picture changes where
that number falls back to 0 or the address does not increase. Elements, in the order JM read them:

    k<n>  mb_skip_run        t<n>  mb_type (codeNum)     s<n>  sub_mb_type
    r0=<n> / r1=<n>  ref_idx_l0 / ref_idx_l1             x<n>  transform_size_8x8_flag
    c<n>  coded_block_pattern (CodedBlockPatternLuma + 16 * CodedBlockPatternChroma)
    q<n>  mb_qp_delta        pcm   I_PCM samples
    <kind>:<block><block>...   residual blocks of one kind, each three characters:
          TotalCoeff (0-9, a-g), TrailingOnes, and the coeff_token table index nC selects
          (0: 0 <= nC < 2, 1: 2 <= nC < 4, 2: 4 <= nC < 8, 3: 8 <= nC; '-' for chroma DC);
          a block with coefficients is followed by (<levels>/<total_zeros>/<runs>): levelVal
          of each coefficient in decoding order (trailing ones first, after the sign and the
          +1 of the first level when TrailingOnes < 3), comma separated; total_zeros (0 when
          TotalCoeff is the block's maximum and it is not coded); run of zeros before each
          coefficient in the same order (run_before, the last one zerosLeft), one character
          each (0-9, a-f).

<kind>: L luma 4x4 (also each 4x4 list of an 8x8 block), D Intra16x16DCLevel, E
Intra16x16ACLevel, C chroma DC, A chroma AC; with ChromaArrayType 3, U / V the Cb / Cr 4x4
blocks, F / H the Cb / Cr Intra16x16DCLevel and G the Cb and Cr Intra16x16ACLevel (JM's trace
names both the same).

The mvd and intra prediction mode elements are not listed: a different length of either moves
the bit offset of the next macroblock.
"""
import os, re, subprocess, sys, tempfile

ldecod, clip = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])

KINDS = {
    "Luma": "L", "Lum16DC": "D", "Lum16AC": "E", "ChrDC": "C", "ChrAC": "A",
    "Luma_add1": "U", "Luma_add1_16DC": "F", "Luma_add1_16AC": "G",
    "Luma_add2": "V", "Luma_add2_16DC": "H", "Luma_add2_16AC": "G",
}
ELEMENTS = {
    "mb_skip_run": "k", "mb_type": "t", "sub_mb_type": "s", "ref_idx_l0": "r0=",
    "ref_idx_l1": "r1=", "transform_size_8x8_flag": "x", "coded_block_pattern": "c",
    "mb_qp_delta": "q",
}
DIGITS = "0123456789abcdefg"

with tempfile.TemporaryDirectory() as work:
    run = subprocess.run([ldecod, "-i", clip, "-o", os.path.join(work, "out.yuv")], cwd=work,
                         capture_output=True, text=True)
    if run.returncode != 0:
        sys.exit(f"ldecod failed:\n{run.stdout}{run.stderr}")
    trace = open(os.path.join(work, "trace_dec.txt"), encoding="latin-1").read().splitlines()

element = re.compile(r"@(\d+)\s+(.*?)\s+([01]+)\s+\(\s*(-?\d+)\)\s*$")
mb_header = re.compile(r"\*+ POC: .* MB: (\d+) Slice: (\d+) Type")
coeffs = re.compile(r"#coeffs (\w+) (-?\d+(?: -?\d+)*) totzeros (\d+) runs (\d+(?: \d+)*)$")
token = re.compile(r"(\w+) # c & tr\.1s\s+(?:vlc=(\d) )?#c=(\d+) #t1=(\d+)")

pic_first, pic_slices, prev = 0, 0, None  # first slice of the picture, its slices, (slice, address)
base = {}  # slice -> bit position of its first macroblock's first element
mbs = []  # [slice, address, offset or None, [element, ...]]
if not any(line.startswith("#coeffs ") for line in trace):
    sys.exit("no #coeffs lines in trace_dec.txt: ldecod lacks the coefficient trace patch (see the top of this script)")
for line in trace:
    m = coeffs.match(line)
    if m:
        out = mbs[-1][3]
        levels = m.group(2).split()
        runs = [int(r) for r in m.group(4).split()]
        assert out[-1].startswith(KINDS[m.group(1)] + ":") and len(runs) == len(levels), line
        assert int(out[-1][-3], 17) == len(levels), line
        out[-1] += f"({','.join(levels)}/{m.group(3)}/{''.join(DIGITS[r] for r in runs)})"
        continue
    m = mb_header.match(line)
    if m:
        addr, s = int(m.group(1)), int(m.group(2))
        if prev is not None and (s < prev[0] or (s == prev[0] and addr <= prev[1])):
            pic_first, pic_slices = pic_first + pic_slices, 0
        pic_slices = max(pic_slices, s + 1)
        prev = (s, addr)
        mbs.append([pic_first + s, addr, None, []])
        continue
    m = element.match(line)
    if not m or not mbs:
        continue
    pos, name, bits, value = int(m.group(1)), m.group(2), m.group(3), int(m.group(4))
    if name.startswith(("SH:", "SPS:", "PPS:", "VUI:", "SEI")):
        continue
    mb = mbs[-1]
    if mb[2] is None:
        mb[2] = pos - base.setdefault(mb[0], pos)
    out = mb[3]
    t = token.match(name)
    if t:
        kind, vlc, total, ones = KINDS[t.group(1)], t.group(2) or "-", int(t.group(3)), t.group(4)
        code = DIGITS[total] + ones + vlc
        if out and out[-1].startswith(kind + ":"):
            out[-1] += code
        else:
            out.append(f"{kind}:{code}")
    elif name in ELEMENTS:
        if name.startswith("ref_idx") and bits == str(value):
            # te(v) with range 1 is one inverted bit; JM traces the bit (its 1-bit ue(v) "1",
            # value 0, does not match this).
            value = 1 - value
        out.append(f"{ELEMENTS[name]}{value}")
    elif name == "pcm_sample_luma" and "pcm" not in out:
        out.append("pcm")

name = os.path.basename(clip)
print(f"# scripts/avc_jm_trace_fixture.py <ldecod> {name}: JM syntax-element trace per macroblock")
for s, addr, off, out in mbs:
    print(s, addr, "-" if off is None else off, *out)
