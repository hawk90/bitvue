#!/usr/bin/env python3
"""The H.264 CAVLC tables of the reference decoder (JM) as a numbers-only test fixture (#1105).

usage: python3 -I scripts/avc_cavlc_table_fixture.py <JM>/source/app/ldecod \\
           > crates/bitvue-avc/tests/fixtures/avc_cavlc_tables.txt

Reads the initialisers of the lentab / codtab arrays in ldecod's vlc.c and of NCBP in vlc.h as
data (nothing of JM is run or copied). One line per codeword, in the standard's indexing:

    coeff_token_<c> <TotalCoeff> <TrailingOnes> <length> <bits>    c: 0 (0 <= nC < 2), 1 (2 <= nC < 4),
                                                                    2 (4 <= nC < 8); Table 9-5
    coeff_token_chroma_dc_<420|422> <TotalCoeff> <TrailingOnes> <length> <bits>   nC -1 / -2
    total_zeros_4x4 <tzVlcIndex> <total_zeros> <length> <bits>                    Tables 9-7, 9-8
    total_zeros_chroma_dc_<420|422> <tzVlcIndex> <total_zeros> <length> <bits>    Tables 9-9a, 9-9b
    run_before <zerosLeft (7: > 6)> <run_before> <length> <bits>                  Table 9-10
    cbp_<intra|inter>_<12|03> <codeNum> <coded_block_pattern>                     Table 9-4

cbp_*_12 is ChromaArrayType 1 or 2, cbp_*_03 ChromaArrayType 0 or 3 (codeNum 0..15). The 6-bit
fixed-length coeff_token of 8 <= nC is no table and is not listed.
"""
import os, re, sys

src = sys.argv[1]
vlc_c = open(os.path.join(src, "vlc.c"), encoding="latin-1").read()
vlc_h = open(os.path.join(src, "vlc.h"), encoding="latin-1").read()


def nested(text):
    """A C brace initialiser as nested lists of ints."""
    text = re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.S)
    tokens = re.findall(r"[{}]|\d+", text)
    stack = [[]]
    for t in tokens:
        if t == "{":
            stack.append([])
        elif t == "}":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(int(t))
    return stack[0][0]


def tables(function):
    """lentab and codtab of the function whose definition starts with `function`."""
    body = vlc_c[vlc_c.index(function):]
    body = body[: body.index("\n}\n")]
    out = {}
    for m in re.finditer(r"static const byte (lentab|codtab)(?:\[[^\]]*\])+\s*=\s*(\{.*?\});", body, re.S):
        out[m.group(1)] = nested(m.group(2))
    return out["lentab"], out["codtab"]


lines = []


def emit(name, row, entry, length, code):
    if length:
        lines.append(f"{name} {row} {entry} {length} {code:0{length}b}")


# coeff_token: lentab[nC class][TrailingOnes][TotalCoeff]
L, C = tables("int readSyntaxElement_NumCoeffTrailingOnes(SyntaxElement")
for c in range(3):
    for tc in range(17):
        for t1 in range(4):
            emit(f"coeff_token_{c}", tc, t1, L[c][t1][tc], C[c][t1][tc])
# chroma DC coeff_token: lentab[0: 4:2:0, 1: 4:2:2][TrailingOnes][TotalCoeff]
L, C = tables("int readSyntaxElement_NumCoeffTrailingOnesChromaDC(")
for f, name in enumerate(["420", "422"]):
    for tc in range(17):
        for t1 in range(4):
            emit(f"coeff_token_chroma_dc_{name}", tc, t1, L[f][t1][tc], C[f][t1][tc])
# total_zeros: lentab[tzVlcIndex - 1][total_zeros]
L, C = tables("int readSyntaxElement_TotalZeros(SyntaxElement")
for i, (lr, cr) in enumerate(zip(L, C)):
    for tz, (l, c) in enumerate(zip(lr, cr)):
        emit("total_zeros_4x4", i + 1, tz, l, c)
L, C = tables("int readSyntaxElement_TotalZerosChromaDC(")
for f, name, rows in [(0, "420", 3), (1, "422", 7)]:
    for i in range(rows):
        for tz, (l, c) in enumerate(zip(L[f][i], C[f][i])):
            emit(f"total_zeros_chroma_dc_{name}", i + 1, tz, l, c)
# run_before: lentab[min(zerosLeft, 7) - 1][run_before]
L, C = tables("int readSyntaxElement_Run(")
for i, (lr, cr) in enumerate(zip(L, C)):
    for run, (l, c) in enumerate(zip(lr, cr)):
        emit("run_before", i + 1, run, l, c)
# coded_block_pattern: NCBP[0: ChromaArrayType 0 / 3, 1: 1 / 2][codeNum][0: intra, 1: inter]
ncbp = vlc_h[vlc_h.index("NCBP[2][48][2]"):]
ncbp = nested(ncbp[ncbp.index("{"): ncbp.index("};") + 1])
for f, suffix, n in [(1, "12", 48), (0, "03", 16)]:
    for col, kind in enumerate(["intra", "inter"]):
        for k in range(n):
            lines.append(f"cbp_{kind}_{suffix} {k} {ncbp[f][k][col]}")

print("# scripts/avc_cavlc_table_fixture.py <JM 19.1 source/app/ldecod>: CAVLC tables of vlc.c / vlc.h")
print("\n".join(lines))
