#!/usr/bin/env python3
"""The H.265 reference decoder's (HM) syntax-element trace of a clip as a compact per-coding-unit
test fixture (#1137, #1134).

usage: python3 -I scripts/hevc_hm_trace_fixture.py patch <HM>             (once, before building)
       python3 -I scripts/hevc_hm_trace_fixture.py trace <TAppDecoder> <clip.hevc> [--pictures 0,1,..] \\
           > crates/bitvue-hevc/tests/fixtures/<clip stem>.hm

HM is not part of the repository and CI needs none. `patch` edits an HM source tree (HM 20.0,
https://vcgit.hhi.fraunhofer.de/jvet/HM) so that TAppDecoder, when the environment variable
BITVUE_TRACE names a file, writes every syntax element of slice_segment_data() it parses to that
file; build it afterwards (`cmake -DCMAKE_BUILD_TYPE=Release`, `make TAppDecoder`). The edits are
the EDITS list below: a print after each element HM's TDecSbac parses (as a guard object that
prints the parse function's output when it returns, or a print at a fixed line), the arithmetic
decoder's state at the start of every CTU and coding unit, and the QpY HM gives each coding unit.
Without BITVUE_TRACE the patched decoder behaves as before.

The fixture has one line per slice segment, CTU and coding unit, in decoding order:

    S <poc> <slice_segment_address> <dependent_slice_segment_flag>
    T <CtbAddrInRs> <substream> @<bit>,<ivlCurrRange>,<ivlOffset>  <elements ...>
    U <x0> <y0> <log2CbSize> @<bit>,<ivlCurrRange>,<ivlOffset>    <elements ...>

<substream> counts the substreams (tiles / CTU rows with entropy_coding_sync) of the slice
segment from 0, <bit> is the arithmetic decoder's position in the substream's RBSP (the bits its
ivlOffset has consumed, 9 after initialization). Elements, each `<tag>=<value>` in the order HM
parsed them (those of the CTU's coding quadtree before its first coding unit, sao() and
split_cu_flag, are on the T line; a split_cu_flag that splits a later quadtree node is on the
line of the coding unit before it):

    sm  sao_merge_left_flag / sao_merge_up_flag     st  SaoTypeIdx (0 off, 1 band, 2 edge)
    so  sao_offset_abs        ss  sao_offset_sign    su  sao_band_position / sao_eo_class
    sp  split_cu_flag         tq  cu_transquant_bypass_flag     sk  cu_skip_flag
    pm  pred_mode_flag        pt  PartMode (0 2Nx2N, 1 2NxN, 2 Nx2N, 3 NxN, 4 2NxnU, 5 2NxnD,
                                  6 nLx2N, 7 nRx2N; also for an intra CU without part_mode)
    pcm pcm_flag              ipm IntraPredModeY of a prediction block (8.4.2)
    cpm intra_chroma_pred_mode as a mode: 36 for 4 (derived from luma), otherwise
        planar 0 / 26 / 10 / DC 1, or 34 where that equals the luma mode (8.4.3, before 4:2:2)
    mf  merge_flag            mi  merge_idx (0 when MaxNumMergeCand is 1)
    id  inter_pred_idc + 1 (1 L0, 2 L1, 3 Bi)       rf  ref_idx_lX
    mvd MvdLX as x,y (0,0 for list 1 with mvd_l1_zero_flag and Bi)   mp  mvp_lX_flag
    rc  rqt_root_cbf          ts  split_transform_flag
    cb<c> cbf_luma (c 0) / cbf_cb (1) / cbf_cr (2), one per coded flag
    dq  CuQpDeltaVal          co  cu_chroma_qp_offset_flag / _idx as 0, 1 or 1 + idx
    tk<c> transform_skip_flag rd<c> explicit rdpcm: 0 off, 1 horizontal, 2 vertical
    cc<c> ResScaleVal (cross_comp_pred)
    r<c>=<pos>:<level>,...    residual_coding of colour component c: TransCoeffLevel of each
                              nonzero coefficient, pos = yC * width + xC in the block
    qp  QpY of the coding unit

The parse functions print where HM reads the element, so the order is the bitstream order.
"""
import os
import re
import subprocess
import sys
import tempfile

DECL = r'''
#include <cstdio>
#include <cstdlib>
extern FILE* g_bvTrace;
class TDecBinCABAC;
extern TDecBinCABAC* g_bvBin;
Void bvState();
#define BVT(...) do { if (g_bvTrace) { fprintf(g_bvTrace, __VA_ARGS__); } } while (0)
struct BvGuardU { const char* t; const UInt& v; ~BvGuardU() { BVT(" %s=%u", t, v); } };
struct BvGuardI { const char* t; const Int& v; ~BvGuardI() { BVT(" %s=%d", t, v); } };
'''

DEFS = r'''
FILE* g_bvTrace = getenv("BITVUE_TRACE") ? fopen(getenv("BITVUE_TRACE"), "w") : NULL;
TDecBinCABAC* g_bvBin = NULL;
Void bvState()
{
  if (g_bvTrace && g_bvBin)
  {
    g_bvBin->bvPrint();
  }
}
Void TDecBinCABAC::bvPrint()
{
  fprintf(g_bvTrace, " @%d,%u,%u", Int(m_pcTComBitstream->getByteLocation() * 8) + m_bitsNeeded + 1, m_uiRange, m_uiValue >> 7);
}
'''

# (file, anchor, replacement): the anchor must occur exactly once.
EDITS = [
    ("TLibDecoder/TDecBinCoderCABAC.h", "class TDecBinCABAC : public TDecBinIf\n{\npublic:\n",
     DECL + "class TDecBinCABAC : public TDecBinIf\n{\npublic:\n  Void bvPrint();\n"),
    ("TLibDecoder/TDecBinCoderCABAC.cpp", "//! \\ingroup TLibDecoder\n", DEFS + "//! \\ingroup TLibDecoder\n"),
    ("TLibDecoder/TDecBinCoderCABAC.cpp", "  m_uiRange    = 510;\n", "  g_bvBin = this;\n  m_uiRange    = 510;\n"),
    # slice segment and CTU starts
    ("TLibDecoder/TDecSlice.cpp", "  // for every CTU in the slice segment...\n",
     "  BVT(\"\\nS %d %d %d\", pcPic->getPOC(), startCtuRsAddr, Int(pcSlice->getDependentSliceSegmentFlag()));\n"
     "  // for every CTU in the slice segment...\n"),
    ("TLibDecoder/TDecSlice.cpp", "    if ( pcSlice->getSPS()->getUseSAO() )\n",
     "    BVT(\"\\nT %u %u\", ctuRsAddr, uiSubStrm);\n    bvState();\n    if ( pcSlice->getSPS()->getUseSAO() )\n"),
    # coding unit start and QpY
    ("TLibDecoder/TDecCu.cpp",
     "  if( uiDepth <= pps.getMaxCuDQPDepth() && pps.getUseDQP())\n  {\n    setdQPFlag(true);",
     "  {\n    UInt bvLog2 = 0;\n    while ((maxCuWidth >> uiDepth) > (1u << bvLog2)) bvLog2++;\n"
     "    BVT(\"\\nU %u %u %u\", uiLPelX, uiTPelY, bvLog2);\n    bvState();\n  }\n"
     "  if( uiDepth <= pps.getMaxCuDQPDepth() && pps.getUseDQP())\n  {\n    setdQPFlag(true);"),
    ("TLibDecoder/TDecCu.cpp", "  isLastCtuOfSliceSegment = xDecodeSliceEnd( pcCU, uiAbsPartIdx );\n}",
     "  BVT(\" qp=%d\", Int(pcCU->getQP(uiAbsPartIdx)));\n  isLastCtuOfSliceSegment = xDecodeSliceEnd( pcCU, uiAbsPartIdx );\n}"),
    ("TLibDecoder/TDecCu.cpp", "#include \"TDecCu.h\"\n", "#include \"TDecCu.h\"\n#include \"TDecBinCoderCABAC.h\"\n"),
    ("TLibDecoder/TDecSlice.cpp", "#include \"TDecSlice.h\"\n", "#include \"TDecSlice.h\"\n#include \"TDecBinCoderCABAC.h\"\n"),
    ("TLibDecoder/TDecSbac.cpp", "#include \"TDecSbac.h\"\n", "#include \"TDecSbac.h\"\n#include \"TDecBinCoderCABAC.h\"\n"),
    # SAO
    ("TLibDecoder/TDecSbac.cpp", "Void TDecSbac::parseSaoMaxUvlc ( UInt& val, UInt maxSymbol )\n{\n",
     "Void TDecSbac::parseSaoMaxUvlc ( UInt& val, UInt maxSymbol )\n{\n  BvGuardU bvg = {\"so\", val};\n"),
    ("TLibDecoder/TDecSbac.cpp", "Void TDecSbac::parseSaoUflc (UInt uiLength, UInt&  riVal)\n{\n",
     "Void TDecSbac::parseSaoUflc (UInt uiLength, UInt&  riVal)\n{\n  BvGuardU bvg = {\"su\", riVal};\n"),
    ("TLibDecoder/TDecSbac.cpp", "Void TDecSbac::parseSaoMerge (UInt&  ruiVal)\n{\n",
     "Void TDecSbac::parseSaoMerge (UInt&  ruiVal)\n{\n  BvGuardU bvg = {\"sm\", ruiVal};\n"),
    ("TLibDecoder/TDecSbac.cpp", "Void TDecSbac::parseSaoTypeIdx (UInt&  ruiVal)\n{\n",
     "Void TDecSbac::parseSaoTypeIdx (UInt&  ruiVal)\n{\n  BvGuardU bvg = {\"st\", ruiVal};\n"),
    ("TLibDecoder/TDecSbac.cpp", "Void TDecSbac::parseSaoSign(UInt& val)\n{\n",
     "Void TDecSbac::parseSaoSign(UInt& val)\n{\n  BvGuardU bvg = {\"ss\", val};\n"),
    # coding quadtree, coding unit, prediction unit
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setDepthSubParts( uiDepth + uiSymbol, uiAbsPartIdx );\n",
     "  BVT(\" sp=%u\", uiSymbol);\n  pcCU->setDepthSubParts( uiDepth + uiSymbol, uiAbsPartIdx );\n"),
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setCUTransquantBypassSubParts(uiSymbol ? true : false, uiAbsPartIdx, uiDepth);\n",
     "  BVT(\" tq=%u\", uiSymbol);\n  pcCU->setCUTransquantBypassSubParts(uiSymbol ? true : false, uiAbsPartIdx, uiDepth);\n"),
    ("TLibDecoder/TDecSbac.cpp",
     "uiCtxSkip ) RExt__DECODER_DEBUG_BIT_STATISTICS_PASS_OPT_ARG(STATS__CABAC_BITS__SKIP_FLAG) );\n",
     "uiCtxSkip ) RExt__DECODER_DEBUG_BIT_STATISTICS_PASS_OPT_ARG(STATS__CABAC_BITS__SKIP_FLAG) );\n  BVT(\" sk=%u\", uiSymbol);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setMergeFlagSubParts( uiSymbol ? true : false, uiAbsPartIdx, uiPUIdx, uiDepth );\n",
     "  BVT(\" mf=%u\", uiSymbol);\n  pcCU->setMergeFlagSubParts( uiSymbol ? true : false, uiAbsPartIdx, uiPUIdx, uiDepth );\n"),
    ("TLibDecoder/TDecSbac.cpp", "  ruiMergeIndex = uiUnaryIdx;\n",
     "  ruiMergeIndex = uiUnaryIdx;\n  BVT(\" mi=%u\", ruiMergeIndex);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  riMVPIdx = uiSymbol;\n", "  riMVPIdx = uiSymbol;\n  BVT(\" mp=%u\", uiSymbol);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setPartSizeSubParts( eMode, uiAbsPartIdx, uiDepth );\n",
     "  BVT(\" pt=%d\", Int(eMode));\n  pcCU->setPartSizeSubParts( eMode, uiAbsPartIdx, uiDepth );\n"),
    ("TLibDecoder/TDecSbac.cpp", "  iPredMode += uiSymbol;\n", "  iPredMode += uiSymbol;\n  BVT(\" pm=%u\", uiSymbol);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  m_pcTDecBinIf->decodeBinTrm(uiSymbol);\n\n#if NH_MV_ENC_DEC_TRAC\n  DTRACE_CU(\"pcm_flag\", uiSymbol)",
     "  m_pcTDecBinIf->decodeBinTrm(uiSymbol);\n  BVT(\" pcm=%u\", uiSymbol);\n\n#if NH_MV_ENC_DEC_TRAC\n  DTRACE_CU(\"pcm_flag\", uiSymbol)"),
    ("TLibDecoder/TDecSbac.cpp", "    pcCU->setIntraDirSubParts(CHANNEL_TYPE_LUMA, (UChar)intraPredMode, absPartIdx+partOffset*j, depth );\n",
     "    BVT(\" ipm=%d\", intraPredMode);\n    pcCU->setIntraDirSubParts(CHANNEL_TYPE_LUMA, (UChar)intraPredMode, absPartIdx+partOffset*j, depth );\n"),
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setIntraDirSubParts( CHANNEL_TYPE_CHROMA, uiSymbol, uiAbsPartIdx, uiDepth );\n",
     "  BVT(\" cpm=%u\", uiSymbol);\n  pcCU->setIntraDirSubParts( CHANNEL_TYPE_CHROMA, uiSymbol, uiAbsPartIdx, uiDepth );\n"),
    ("TLibDecoder/TDecSbac.cpp", "  ruiInterDir = uiSymbol;\n", "  ruiInterDir = uiSymbol;\n  BVT(\" id=%u\", uiSymbol);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  riRefFrmIdx = uiSymbol;\n", "  riRefFrmIdx = uiSymbol;\n  BVT(\" rf=%u\", uiSymbol);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  const TComMv cMv( uiHorSign ? -Int( uiHorAbs ): uiHorAbs, uiVerSign ? -Int( uiVerAbs ) : uiVerAbs );\n",
     "  const TComMv cMv( uiHorSign ? -Int( uiHorAbs ): uiHorAbs, uiVerSign ? -Int( uiVerAbs ) : uiVerAbs );\n"
     "  BVT(\" mvd=%d,%d\", cMv.getHor(), cMv.getVer());\n"),
    # transform tree and unit
    ("TLibDecoder/TDecSbac.cpp",
     "Void TDecSbac::parseTransformSubdivFlag( UInt& ruiSubdivFlag, UInt uiLog2TransformBlockSize )\n{\n",
     "Void TDecSbac::parseTransformSubdivFlag( UInt& ruiSubdivFlag, UInt uiLog2TransformBlockSize )\n{\n"
     "  BvGuardU bvg = {\"ts\", ruiSubdivFlag};\n"),
    ("TLibDecoder/TDecSbac.cpp", "  uiQtRootCbf = uiSymbol;\n", "  uiQtRootCbf = uiSymbol;\n  BVT(\" rc=%u\", uiSymbol);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setQPSubParts(qp, uiAbsPartIdx, uiDepth);\n  pcCU->setCodedQP(qp);\n",
     "  BVT(\" dq=%d\", uiDQp > 0 ? iDQp : 0);\n  pcCU->setQPSubParts(qp, uiAbsPartIdx, uiDepth);\n  pcCU->setCodedQP(qp);\n"),
    ("TLibDecoder/TDecSbac.cpp", "  cu->setChromaQpAdjSubParts( symbol, absPartIdx, depth );\n",
     "  BVT(\" co=%u\", symbol);\n  cu->setChromaQpAdjSubParts( symbol, absPartIdx, depth );\n"),
    ("TLibDecoder/TDecSbac.cpp", "      pcCU->setCbfPartRange((uiCbf << subTUDepth), compID, subTUAbsPartIdx, partIdxesPerSubTU);\n",
     "      BVT(\" cb%d=%u\", Int(compID), uiCbf);\n      pcCU->setCbfPartRange((uiCbf << subTUDepth), compID, subTUAbsPartIdx, partIdxesPerSubTU);\n"),
    ("TLibDecoder/TDecSbac.cpp", "    pcCU->setCbfSubParts((uiCbf << lowestTUDepth), compID, absPartIdx, rTu.GetTransformDepthTotalAdj(compID));\n",
     "    BVT(\" cb%d=%u\", Int(compID), uiCbf);\n    pcCU->setCbfSubParts((uiCbf << lowestTUDepth), compID, absPartIdx, rTu.GetTransformDepthTotalAdj(compID));\n"),
    ("TLibDecoder/TDecSbac.cpp", "  pcCU->setTransformSkipPartRange( useTransformSkip, component, uiAbsPartIdx, rTu.GetAbsPartIdxNumParts(component));\n",
     "  BVT(\" tk%d=%u\", Int(component), useTransformSkip);\n"
     "  pcCU->setTransformSkipPartRange( useTransformSkip, component, uiAbsPartIdx, rTu.GetAbsPartIdxNumParts(component));\n"),
    ("TLibDecoder/TDecSbac.cpp", "    pcCU->setCrossComponentPredictionAlphaPartRange( alpha, compID, uiAbsPartIdx, rTu.GetAbsPartIdxNumParts( compID ) );\n",
     "    BVT(\" cc%d=%d\", Int(compID), Int(alpha));\n"
     "    pcCU->setCrossComponentPredictionAlphaPartRange( alpha, compID, uiAbsPartIdx, rTu.GetAbsPartIdxNumParts( compID ) );\n"),
    ("TLibDecoder/TDecSbac.cpp", "  assert(tuHeight == tuWidth);\n",
     "  assert(tuHeight == tuWidth);\n  struct BvRd { TComDataCU* c; ComponentID k; UInt p; ~BvRd() { BVT(\" rd%d=%d\", Int(k), Int(c->getExplicitRdpcmMode(k, p))); } } bvrd = {cu, compID, absPartIdx};\n"),
    ("TLibDecoder/TDecSbac.cpp",
     "  printSBACCoeffData(uiPosLastX, uiPosLastY, uiWidth, uiHeight, compID, uiAbsPartIdx, codingParameters.scanType, pcCoef);\n#endif\n\n  return;\n",
     "  printSBACCoeffData(uiPosLastX, uiPosLastY, uiWidth, uiHeight, compID, uiAbsPartIdx, codingParameters.scanType, pcCoef);\n#endif\n"
     "  BVT(\" r%d=\", Int(compID));\n  for (UInt bvp = 0; bvp < uiWidth * uiHeight; bvp++)\n  {\n"
     "    if (pcCoef[bvp] != 0)\n    {\n      BVT(\"%u:%d,\", bvp, Int(pcCoef[bvp]));\n    }\n  }\n\n  return;\n"),
]


def patch(hm):
    lib = os.path.join(hm, "source", "Lib")
    for path, anchor, replacement in EDITS:
        full = os.path.join(lib, path)
        text = open(full, encoding="latin-1").read()
        count = text.count(anchor)
        if count != 1:
            sys.exit(f"{path}: anchor found {count} times:\n{anchor}")
        open(full, "w", encoding="latin-1").write(text.replace(anchor, replacement))


def trace(decoder, clip, pictures=None):
    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, "trace.txt")
        env = dict(os.environ, BITVUE_TRACE=out)
        run = subprocess.run([decoder, "-b", os.path.abspath(clip), "-o", os.path.join(tmp, "rec.yuv")],
                             cwd=tmp, env=env, stdout=subprocess.DEVNULL)
        lines = [l.strip() for l in open(out).read().split("\n") if l.strip()]
    if pictures is not None:
        # keep the pictures (decoding order, from 0) asked for: a picture starts at its slice
        # segment with slice_segment_address 0
        keep = {int(p) for p in pictures.split(",")}
        kept, k = [], -1
        for line in lines:
            if re.match(r"S -?\d+ 0 ", line):
                k += 1
            if k in keep:
                kept.append(line)
        lines = kept
    args = f" --pictures {pictures}" if pictures is not None else ""
    print(f"# scripts/hevc_hm_trace_fixture.py trace <HM 20.0 TAppDecoder> {os.path.basename(clip)}{args}")
    if pictures is not None:
        print(f"# pictures {pictures}")
    if run.returncode != 0:
        # The reference decoder gave up (a stream it cannot decode): the trace is what it parsed
        # until then, its last line cut where it stopped.
        print(f"# stopped: exit status {run.returncode}")
    for line in lines:
        # a trailing comma after the last coefficient of a block
        print(re.sub(r",(?= |$)", "", line))


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "patch":
        patch(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "trace":
        trace(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 6 and sys.argv[1] == "trace" and sys.argv[4] == "--pictures":
        trace(sys.argv[2], sys.argv[3], sys.argv[5])
    else:
        sys.exit(__doc__)
