#!/usr/bin/env python3
"""The H.264 reference decoder's (JM) syntax-element trace of a CAVLC or CABAC clip as a compact
per-macroblock test fixture (#1105, #1022).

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

For CABAC clips JM's trace has no bit positions (it numbers the bins' syntax elements) and prints
the decoded coefficients only as runs and levels without coded_block_flag, so ldecod also needs
this patch, which traces the arithmetic decoder's state at the start of each macroblock and, for
each residual block, coded_block_flag ('-' when it is not coded and inferred 1) and the
coefficients by levelListIdx:

    --- a/source/app/ldecod/image.c   (decode_one_slice, after the "*** POC" macroblock header)
    +++ b/source/app/ldecod/image.c
    +    if (p_Vid->active_pps->entropy_coding_mode_flag)
    +    {
    +      DecodingEnvironment *dep = &currSlice->partArr[0].de_cabac;
    +      fprintf(p_Dec->p_trace, "#engine %d %u %u\\n", arideco_bits_read(dep), dep->Drange,
    +              dep->Dvalue >> dep->DbitsLeft);
    +    }
    --- a/source/app/ldecod/cabac.c   (readRunLevel_CABAC, at the end of the `*coeff_ctr < 0` branch)
    +++ b/source/app/ldecod/cabac.c
    +#if TRACE
    +    {
    +      int k, t = se->context;
    +      int coded = !((t == LUMA_8x8 || t == CB_8x8 || t == CR_8x8) &&
    +        (currSlice->dec_picture->chroma_format_idc != YUV444 || currMB->p_Vid->separate_colour_plane_flag));
    +      fprintf(p_Dec->p_trace, "#blk %d %s", t, coded ? (*coeff_ctr ? "1" : "0") : "-");
    +      if (*coeff_ctr)
    +        for (k = 0; k <= maxpos[t]; k++)
    +          if (coeff[k])
    +            fprintf(p_Dec->p_trace, " %d:%d", k, coeff[k]);
    +      fprintf(p_Dec->p_trace, "\\n");
    +    }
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

CABAC macroblocks: <bit offset> is the position of the arithmetic decoder (bits it has read, so 9
at the first macroblock of a slice) and every skipped macroblock has its own. Elements:

    r<codIRange>:<codIOffset>   the decoder's state at the start of the macroblock
    k<n>  mb_skip_flag       t<n>  mb_type (the value of Tables 7-11, 7-13, 7-14; JM's P slice
                                   numbering, one higher, is converted)
    s<n>  sub_mb_type        r0=<n> / r1=<n>  ref_idx_l0 / ref_idx_l1
    m0=<x>,<y> / m1=<x>,<y>  mvd_l0 / mvd_l1 of one partition
    x<n>  transform_size_8x8_flag
    i<modes>  prev_intra4x4/8x8_pred_mode_flag and rem_intra4x4/8x8_pred_mode of the 16 (4) blocks:
          '.' for a flag 1, else the rem value
    p<n>  intra_chroma_pred_mode     c<n>  coded_block_pattern    q<n>  mb_qp_delta
    pcm   I_PCM samples
    <kind>:<block><block>...   residual blocks of one kind: coded_block_flag 0 or 1, or '-' when
          it is not coded (an 8x8 block without ChromaArrayType 3); a block with coefficients is
          followed by (<levelListIdx>:<level>,...)

end_of_slice_flag is not listed (JM does not trace the one after the last macroblock of a picture):
the decoder state of the next macroblock covers the others, the test the end of the slice.

<kind> by ctxBlockCat: D 0 (Intra16x16DCLevel), E 1 (Intra16x16ACLevel), L 2 (luma 4x4), C 3
(chroma DC), A 4 (chroma AC), B 5 (luma 8x8), F G U M 6-9 (Cb DC, AC, 4x4, 8x8) and H K V N
10-13 (Cr) with ChromaArrayType 3.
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
mb_header = re.compile(r"\*+ POC: .* MB: (\d+) Slice: (\d+) Type (\d+)")
coeffs = re.compile(r"#coeffs (\w+) (-?\d+(?: -?\d+)*) totzeros (\d+) runs (\d+(?: \d+)*)$")
token = re.compile(r"(\w+) # c & tr\.1s\s+(?:vlc=(\d) )?#c=(\d+) #t1=(\d+)")

cabac_element = re.compile(r"@(\d+)\s+(.*?)\s+\(\s*(-?\d+)\)\s*$")
engine = re.compile(r"#engine (\d+) (\d+) (\d+)$")
block = re.compile(r"#blk (\d+) ([01-])((?: \d+:-?\d+)*)$")
CABAC_KINDS = {0: "D", 1: "E", 2: "B", 5: "L", 6: "C", 7: "A", 8: "C", 10: "F", 11: "G", 12: "M",
               15: "U", 16: "H", 17: "K", 18: "N", 21: "V"}
CABAC_ELEMENTS = {"sub_mb_type": "s", "ref_idx_l0": "r0=", "ref_idx_l1": "r1=",
                  "transform_size_8x8_flag": "x", "coded_block_pattern": "c", "mb_qp_delta": "q",
                  "intra_chroma_pred_mode": "p"}
slice_type = None  # JM's slice type of the current macroblock (0 P, 1 B, 2 I, 3 SP, 4 SI)
pic_first, pic_slices, prev = 0, 0, None  # first slice of the picture, its slices, (slice, address)
base = {}  # slice -> bit position of its first macroblock's first element
mbs = []  # [slice, address, offset or None, [element, ...]]
if not any(line.startswith(("#coeffs ", "#engine ")) for line in trace):
    sys.exit("no #coeffs / #engine lines in trace_dec.txt: ldecod lacks the trace patches (see the top of this script)")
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
        slice_type = int(m.group(3))
        mbs.append([pic_first + s, addr, None, []])
        continue
    m = engine.match(line)
    if m and mbs:
        mb = mbs[-1]
        bits = int(m.group(1))
        mb[2] = bits - base.setdefault(mb[0], bits - 9)
        mb[3].append(f"r{m.group(2)}:{m.group(3)}")
        continue
    m = block.match(line)
    if m:
        out = mbs[-1][3]
        kind, code = CABAC_KINDS[int(m.group(1))], m.group(2)
        if code != "0":
            code += "(" + ",".join(m.group(3).split()) + ")"
        if out and out[-1].startswith(kind + ":"):
            out[-1] += code
        else:
            out.append(f"{kind}:{code}")
        continue
    if "pcm_byte luma" in line and mbs and mbs[-1][3] and mbs[-1][3][0].startswith("r"):
        if "pcm" not in mbs[-1][3]:
            mbs[-1][3].append("pcm")
        continue
    m = cabac_element.match(line)
    if m and mbs and mbs[-1][3] and mbs[-1][3][0].startswith("r") and ":" in mbs[-1][3][0]:
        name, value = m.group(2), int(m.group(3))
        out = mbs[-1][3]
        if name == "mb_skip_flag":
            out.append(f"k{1 - value}")  # JM traces 1 for a coded macroblock
        elif name == "mb_type":
            out.append(f"t{value - 1 if slice_type in (0, 3) else value}")
        elif name.startswith("mvd"):
            # mvd0_lX / mvd1_lX (16x16), or mvd_lX for both components (other partitions)
            lst = name[-1]
            if out[-1].startswith(f"m{lst}=") and "," not in out[-1]:
                assert name[3] in "1_", line
                out[-1] += f",{value}"
            else:
                assert name[3] in "0_", line
                out.append(f"m{lst}={value}")
        elif name == "intra4x4_pred_mode":
            mode = "." if value == -1 else str(value)
            if out[-1].startswith("i"):
                out[-1] += mode
            else:
                out.append("i" + mode)
        elif name in CABAC_ELEMENTS:
            out.append(f"{CABAC_ELEMENTS[name]}{value}")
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
    elif name in ("pcm_sample_luma", "pcm_byte luma") and "pcm" not in out:
        out.append("pcm")

name = os.path.basename(clip)
print(f"# scripts/avc_jm_trace_fixture.py <ldecod> {name}: JM syntax-element trace per macroblock")
for s, addr, off, out in mbs:
    print(s, addr, "-" if off is None else off, *out)
