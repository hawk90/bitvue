#!/usr/bin/env python3
"""The H.266 reference decoder's (VTM) syntax-element trace of a clip as a compact per-coding-unit
test fixture (#1137, #992, #994, #996, #997).

usage: python3 -I scripts/vvc_vtm_trace_fixture.py patch <VTM>              (once, before building)
       python3 -I scripts/vvc_vtm_trace_fixture.py trace <DecoderApp> <clip.266> [--pictures 0,1,..] \\
           > crates/bitvue-vvc/tests/fixtures/<clip stem>.vtm

VTM is not part of the repository and CI needs none. `patch` edits a VTM source tree (VTM 24.0,
https://vcgit.hhi.fraunhofer.de/jvet/VVCSoftware_VTM) so that DecoderApp, when the environment
variable BITVUE_TRACE names a file, writes every syntax element of slice_data() it parses to that
file; build it afterwards (`cmake -DCMAKE_BUILD_TYPE=Release -DENABLE_TRACING=ON`,
`ninja DecoderApp`). The edits are the EDITS list below: a print where VTM's CABACReader parses
an element (mostly by wrapping the decodeBin call), the arithmetic decoder's state at the start
of every CTU and coding unit, the coefficients of each residual block and the QpY VTM gives each
coding unit. Without BITVUE_TRACE the patched decoder behaves as before.

The fixture has one line per slice, CTU and coding unit, in decoding order:

    S <poc> <first CTB address of the slice>
    T <CtbAddrInRs> <substream> @<bit>,<ivlCurrRange>,<ivlOffset>  <elements ...>
    U <tree> <x> <y> <w> <h> @<bit>,<ivlCurrRange>,<ivlOffset>     <elements ...>

<substream> counts the entry points of the slice from 0 (it stays 0 without entry points),
<bit> is the arithmetic decoder's position in that substream (the bits its ivlOffset has
consumed, 9 after initialization). <tree> is 0 for a coding unit of a single tree, 1 for the
luma and 2 for the chroma coding unit of a dual or local dual tree; x, y, w, h are in luma
samples. Elements, each `<tag>=<value>`, in the order VTM parsed them (split elements before a
CTU's first coding unit are on its T line, later ones on the line of the coding unit before):

    sm  SAO merge (0 left, 1 up)    s<c> SAO of component c: SaoTypeIdx-like class (0..3 edge
                                         class, 4 band), band position (0 for edge), 4 offsets
    al<c> alf_ctb_flag   au alf_use_aps_flag  ai alf luma filter index (APS or fixed)
    aa<c> alf_ctb_filter_alt_idx            cc<c> alf_ctb_cc_cb/cr_idc
    sp  split (0 none, 1 quad, 2 bt hor, 3 bt ver, 4 tt hor, 5 tt ver)    mc mode_constraint_flag
    sk  cu_skip_flag   ibc pred_mode_ibc_flag   pm pred_mode_flag   plt pred_mode_plt_flag
    act cu_act_enabled_flag      md  CuPredMode (0 inter, 1 intra, 2 IBC, 3 palette)
    bd<c> intra_bdpcm_luma/chroma: 0 off, 1 horizontal, 2 vertical
    mip intra_mip_flag   mt intra_mip_transposed_flag   mm intra_mip_mode
    mrl intra_luma_ref_idx   isp 0 / 1 horizontal / 2 vertical   mpm intra_luma_mpm_flag
    pi  MPM index (0 planar, 1..4 intra_luma_mpm_idx + 1)   pr intra_luma_mpm_remainder
    cf  cclm_mode_flag   cl cclm_mode_idx   cm intra_chroma_pred_mode (4 for the DM mode)
    mf  general_merge_flag  sb merge_subblock_flag  rg regular_merge_flag  mv mmvd base,step,dir
    mmf mmvd_merge_flag  ci ciip_flag  mi merge index  gd,g0,g1 GPM partition and merge indices
    id  inter_pred_idc + 1 (B slices)  af inter_affine_flag  at cu_affine_type_flag
    sy  sym_mvd_flag  rf<l> ref_idx_lX  mvd x,y of each mvd_coding()  mp mvp_lX/l1_flag
    iv  AMVR mode (0 quarter, 1 full, 2 four, 3 half sample)  aiv affine AMVR  bw bcw_idx (bins)
    rc  cu_coded_flag   sf cu_sbt_flag   st SBT type,position (1 ver half, 2 hor half, 3 ver
        quarter, 4 hor quarter)
    tu  x,y,w,h of a transform unit  cb<c> tu_y/cb/cr_coded_flag  dq CuQpDeltaVal
    co  cu_chroma_qp_offset (0, or 1 + idx)  jc tu_joint_cbcr_residual_flag
    ts<c> transform_skip_flag  r<c>=<pos>:<level>,... TransCoeffLevel of the nonzero
        coefficients of the residual block of component c, pos = yC * width + xC
    lf  lfnst_idx   mx mts_idx   qp QpY of the coding unit

A palette coding unit's palette syntax is not traced (the walk does not parse palette coding).
"""
import os
import re
import subprocess
import sys
import tempfile

HELPERS = r'''
#include <cstdio>
#include <cstdlib>
extern FILE* g_bvTrace;
#define BVT(...) do { if (g_bvTrace) { fprintf(g_bvTrace, __VA_ARGS__); } } while (0)
static inline unsigned bvVal(const char* tag, unsigned v) { BVT(" %s=%u", tag, v); return v; }
'''

SAO_GUARD = r'''
struct BvSaoGuard
{
  const SAOBlkParam& p;
  ~BvSaoGuard()
  {
    if (p[COMPONENT_Y].modeIdc == SAOMode::MERGE || p[COMPONENT_Cb].modeIdc == SAOMode::MERGE)
    {
      const SAOOffset& o = p[COMPONENT_Y].modeIdc == SAOMode::MERGE ? p[COMPONENT_Y] : p[COMPONENT_Cb];
      BVT(" sm=%d", int(o.typeIdc.mergeType));
      return;
    }
    for (int c = 0; c < MAX_NUM_COMPONENT; c++)
    {
      const SAOOffset& o = p[ComponentID(c)];
      if (o.modeIdc != SAOMode::NEW)
      {
        continue;
      }
      const int t = int(o.typeIdc.newType);
      if (o.typeIdc.newType == SAOModeNewTypes::START_BO)
      {
        BVT(" s%d=4,%d", c, o.typeAuxInfo);
        for (int k = 0; k < 4; k++)
        {
          BVT(",%d", o.offset[(o.typeAuxInfo + k) % MAX_NUM_SAO_CLASSES]);
        }
      }
      else
      {
        BVT(" s%d=%d,0,%d,%d,%d,%d", c, t, o.offset[0], o.offset[1], o.offset[3], o.offset[4]);
      }
    }
  }
};

void CABACReader::sao( CodingStructure& cs, unsigned ctuRsAddr )
{'''

COEFFS = r'''
static void bvCoeffs(const TransformUnit& tu, ComponentID c)
{
  if (!g_bvTrace || (c == COMPONENT_Cr && tu.jointCbCr == 3))
  {
    return;
  }
  const CCoeffBuf b = tu.getCoeffs(c);
  BVT(" r%d=", int(c));
  for (int y = 0; y < int(b.height); y++)
  {
    for (int x = 0; x < int(b.width); x++)
    {
      if (b.at(x, y) != 0)
      {
        BVT("%d:%d,", y * int(b.width) + x, int(b.at(x, y)));
      }
    }
  }
}

void CABACReader::transform_unit( TransformUnit& tu, CUCtx& cuCtx, Partitioner& partitioner, const int subTuCounter)
{'''

R = "DecoderLib/CABACReader.cpp"
# (file, anchor, replacement, occurrences): every occurrence of anchor is replaced; their number
# must be `occurrences`.
EDITS = [
    ("DecoderLib/BinDecoder.h", "class BinDecoderBase : public Ctx\n{\n",
     HELPERS + "class BinDecoderBase : public Ctx\n{\npublic:\n"
     "  void bvState() { BVT(\" @%u,%u,%u\", getNumBitsRead() + 1, m_range, m_value >> 7); }\n", 1),
    ("DecoderLib/BinDecoder.cpp", "template<class BinProbModel>\nBinDecoderBase::BinDecoderBase",
     "FILE* g_bvTrace = getenv(\"BITVUE_TRACE\") ? fopen(getenv(\"BITVUE_TRACE\"), \"w\") : nullptr;\n\n"
     "template<class BinProbModel>\nBinDecoderBase::BinDecoderBase", 1),
    ("DecoderLib/CABACReader.h", "  const Ctx &getCtx() const { return m_binDecoder.getCtx(); }\n",
     "  const Ctx &getCtx() const { return m_binDecoder.getCtx(); }\n  void bvState() { m_binDecoder.bvState(); }\n", 1),
    # slice and CTU starts
    ("DecoderLib/DecSlice.cpp", "  // Quantization parameter\n",
     "  BVT(\"\\nS %d %u\", slice->getPOC(), slice->getCtuAddrInSlice(0));\n  // Quantization parameter\n", 1),
    ("DecoderLib/DecSlice.cpp", "    cabacReader.coding_tree_unit( cs, ctuArea, pic->m_prevQP, ctuRsAddr );\n",
     "    BVT(\"\\nT %u %u\", ctuRsAddr, subStrmId);\n    cabacReader.bvState();\n"
     "    cabacReader.coding_tree_unit( cs, ctuArea, pic->m_prevQP, ctuRsAddr );\n", 1),
    # SAO, ALF
    (R, "void CABACReader::sao( CodingStructure& cs, unsigned ctuRsAddr )\n{", SAO_GUARD, 1),
    (R, "  // merge\n  const int frameWidthInCtus = cs.pcv->widthInCtus;\n",
     "  BvSaoGuard bvSao{ saoCtuParams };\n  // merge\n  const int frameWidthInCtus = cs.pcv->widthInCtus;\n", 1),
    (R, "        const bool enabled = m_binDecoder.decodeBin(Ctx::alfCtbFlag(compIdx * 3 + ctx)) != 0;\n",
     "        const bool enabled = m_binDecoder.decodeBin(Ctx::alfCtbFlag(compIdx * 3 + ctx)) != 0;\n"
     "        BVT(\" al%d=%d\", compIdx, int(enabled));\n", 1),
    (R, "  AlfMode *alfModes   = cs.slice->getPic()->getAlfModes(COMPONENT_Y);\n",
     "  BVT(\" au=%d ai=%d\", int(alfUseApsFlag), int(m) - int(alfUseApsFlag ? AlfMode::LUMA0 : AlfMode::LUMA_FIXED0));\n"
     "  AlfMode *alfModes   = cs.slice->getPic()->getAlfModes(COMPONENT_Y);\n", 1),
    (R, "            alfModes[ctuRsAddr] = AlfMode::CHROMA0 + decoded;\n",
     "            BVT(\" aa%d=%d\", compIdx, int(decoded));\n            alfModes[ctuRsAddr] = AlfMode::CHROMA0 + decoded;\n", 1),
    (R, "  filterControlIdc[curIdx] = idcVal;\n",
     "  BVT(\" cc%d=%d\", int(compID), idcVal);\n  filterControlIdc[curIdx] = idcVal;\n", 1),
    # coding tree
    (R, "  if( !isSplit )\n  {\n    return CU_DONT_SPLIT;\n  }\n",
     "  if( !isSplit )\n  {\n    BVT(\" sp=0\");\n    return CU_DONT_SPLIT;\n  }\n", 1),
    (R, "  if( isQt )\n  {\n    return CU_QUAD_SPLIT;\n  }\n",
     "  if( isQt )\n  {\n    BVT(\" sp=1\");\n    return CU_QUAD_SPLIT;\n  }\n", 1),
    (R, "  DTRACE( g_trace_ctx, D_SYNTAX, \"split_cu_mode() ctxHv=%d ctx12=%d mode=%d\\n\", ctxBttHV, isVer ? ctxBttV12 : ctxBttH12, mode );\n",
     "  BVT(\" sp=%d\", mode == CU_HORZ_SPLIT ? 2 : mode == CU_VERT_SPLIT ? 3 : mode == CU_TRIH_SPLIT ? 4 : 5);\n", 1),
    (R, "    bool flag = m_binDecoder.decodeBin(Ctx::ModeConsFlag(ctxIdx));\n",
     "    bool flag = bvVal(\"mc\", m_binDecoder.decodeBin(Ctx::ModeConsFlag(ctxIdx)));\n", 1),
    (R, "  coding_unit( cu, partitioner, cuCtx );\n",
     "  coding_unit( cu, partitioner, cuCtx );\n  BVT(\" qp=%d\", int(cu.qp));\n", 1),
    # coding unit
    (R, "  DTRACE( g_trace_ctx, D_SYNTAX, \"coding_unit() treeType=%d modeType=%d\\n\", cu.treeType, cu.modeType );\n",
     "  BVT(\"\\nU %d %d %d %d %d\", cu.isSepTree() ? (isLuma(cu.chType) ? 1 : 2) : 0,"
     " cu.block(cu.chType).lumaPos().x, cu.block(cu.chType).lumaPos().y,"
     " cu.block(cu.chType).lumaSize().width, cu.block(cu.chType).lumaSize().height);\n"
     "  m_binDecoder.bvState();\n", 1),
    (R, "  if( cu.skip )\n  {\n    cu.colorTransform = false;\n",
     "  if( cu.skip )\n  {\n    BVT(\" md=%d\", int(cu.predMode));\n    cu.colorTransform = false;\n", 1),
    (R, "  pred_mode ( cu );\n", "  pred_mode ( cu );\n  BVT(\" md=%d\", int(cu.predMode));\n", 1),
    (R, "unsigned skip  = m_binDecoder.decodeBin(Ctx::SkipFlag(ctxId));",
     "unsigned skip  = bvVal(\"sk\", m_binDecoder.decodeBin(Ctx::SkipFlag(ctxId)));", 1),
    (R, "unsigned skip   = m_binDecoder.decodeBin(Ctx::SkipFlag(ctxId));",
     "unsigned skip   = bvVal(\"sk\", m_binDecoder.decodeBin(Ctx::SkipFlag(ctxId)));", 1),
    (R, "m_binDecoder.decodeBin(Ctx::IBCFlag(ctxidx))", "bvVal(\"ibc\", m_binDecoder.decodeBin(Ctx::IBCFlag(ctxidx)))", 3),
    (R, "m_binDecoder.decodeBin(Ctx::PredMode(DeriveCtx::CtxPredModeFlag(cu)))",
     "bvVal(\"pm\", m_binDecoder.decodeBin(Ctx::PredMode(DeriveCtx::CtxPredModeFlag(cu))))", 2),
    (R, "m_binDecoder.decodeBin(Ctx::PLTFlag(0))", "bvVal(\"plt\", m_binDecoder.decodeBin(Ctx::PLTFlag(0)))", 4),
    (R, "cu.colorTransform = (m_binDecoder.decodeBin(Ctx::ACTFlag()));",
     "cu.colorTransform = (bvVal(\"act\", m_binDecoder.decodeBin(Ctx::ACTFlag())));", 1),
    # intra
    (R, "  if (isLuma(compID))\n  {\n    cu.bdpcmMode = bdpcmMode;\n",
     "  BVT(\" bd%d=%d\", isLuma(compID) ? 0 : 1, int(bdpcmMode));\n  if (isLuma(compID))\n  {\n    cu.bdpcmMode = bdpcmMode;\n", 1),
    (R, "  cu.mipFlag     = m_binDecoder.decodeBin(Ctx::MipFlag(ctxId));\n",
     "  cu.mipFlag     = bvVal(\"mip\", m_binDecoder.decodeBin(Ctx::MipFlag(ctxId)));\n", 1),
    (R, "  cu.intraDir[ChannelType::LUMA] = mipMode;\n",
     "  cu.intraDir[ChannelType::LUMA] = mipMode;\n  BVT(\" mt=%d mm=%u\", int(cu.mipTransposedFlag), mipMode);\n", 1),
    (R, "  cu.multiRefIdx = multiRefIdx;\n}\n", "  cu.multiRefIdx = multiRefIdx;\n  BVT(\" mrl=%d\", multiRefIdx);\n}\n", 1),
    (R, "    cu.ispMode = m_binDecoder.decodeBin(Ctx::ISPMode(1)) ? ISPType::VER : ISPType::HOR;\n  }\n",
     "    cu.ispMode = m_binDecoder.decodeBin(Ctx::ISPMode(1)) ? ISPType::VER : ISPType::HOR;\n  }\n"
     "  BVT(\" isp=%d\", cu.ispMode == ISPType::NONE ? 0 : cu.ispMode == ISPType::HOR ? 1 : 2);\n", 1),
    (R, "    mpmFlag = m_binDecoder.decodeBin(Ctx::IntraLumaMpmFlag());\n",
     "    mpmFlag = bvVal(\"mpm\", m_binDecoder.decodeBin(Ctx::IntraLumaMpmFlag()));\n", 1),
    (R, "    cu.intraDir[ChannelType::LUMA] = mpm_pred[ipred_idx];\n",
     "    BVT(\" pi=%u\", ipred_idx);\n    cu.intraDir[ChannelType::LUMA] = mpm_pred[ipred_idx];\n", 1),
    (R, "    xReadTruncBinCode(ipred_mode, NUM_LUMA_MODE - NUM_MOST_PROBABLE_MODES);\n",
     "    xReadTruncBinCode(ipred_mode, NUM_LUMA_MODE - NUM_MOST_PROBABLE_MODES);\n    BVT(\" pr=%u\", ipred_mode);\n", 1),
    (R, "    bool isLMCMode = m_binDecoder.decodeBin(Ctx::CclmModeFlag(0)) ? true : false;\n",
     "    bool isLMCMode = bvVal(\"cf\", m_binDecoder.decodeBin(Ctx::CclmModeFlag(0))) ? true : false;\n", 1),
    (R, "  return true; //it will only enter",
     "  BVT(\" cl=%d\", symbol);\n  return true; //it will only enter", 1),
    (R, "  if (m_binDecoder.decodeBin(Ctx::IntraChromaPredMode(0)) == 0)\n  {\n",
     "  if (m_binDecoder.decodeBin(Ctx::IntraChromaPredMode(0)) == 0)\n  {\n    BVT(\" cm=4\");\n", 1),
    (R, "  unsigned candId = m_binDecoder.decodeBinsEP(2);\n",
     "  unsigned candId = m_binDecoder.decodeBinsEP(2);\n  BVT(\" cm=%u\", candId);\n", 1),
    # inter
    (R, "  cu.mergeFlag = (m_binDecoder.decodeBin(Ctx::MergeFlag()));\n",
     "  cu.mergeFlag = (bvVal(\"mf\", m_binDecoder.decodeBin(Ctx::MergeFlag())));\n", 1),
    (R, "    cu.affine      = m_binDecoder.decodeBin(Ctx::SubblockMergeFlag(ctxId));\n",
     "    cu.affine      = bvVal(\"sb\", m_binDecoder.decodeBin(Ctx::SubblockMergeFlag(ctxId)));\n", 1),
    (R, "      cu.regularMergeFlag = m_binDecoder.decodeBin(Ctx::RegularMergeFlag(cu.skip ? 0 : 1));\n",
     "      cu.regularMergeFlag = bvVal(\"rg\", m_binDecoder.decodeBin(Ctx::RegularMergeFlag(cu.skip ? 0 : 1)));\n", 1),
    (R, "        cu.mmvdMergeFlag = m_binDecoder.decodeBin(Ctx::MmvdFlag(0));\n",
     "        cu.mmvdMergeFlag = bvVal(\"mmf\", m_binDecoder.decodeBin(Ctx::MmvdFlag(0)));\n", 1),
    (R, "  cu.ciipFlag = (m_binDecoder.decodeBin(Ctx::CiipFlag()));\n",
     "  cu.ciipFlag = (bvVal(\"ci\", m_binDecoder.decodeBin(Ctx::CiipFlag())));\n", 1),
    (R, "    DTRACE( g_trace_ctx, D_SYNTAX, \"aff_merge_idx() aff_merge_idx=%d\\n\", cu.mergeIdx );\n",
     "    BVT(\" mi=%d\", int(cu.mergeIdx));\n", 1),
    (R, "    DTRACE(g_trace_ctx, D_SYNTAX, \"merge_idx() merge_idx=%d\\n\", cu.mergeIdx);\n",
     "    BVT(\" mi=%d\", int(cu.mergeIdx));\n", 1),
    (R, "      cu.geoMergeIdx = { mergeCand0, mergeCand1 };\n",
     "      cu.geoMergeIdx = { mergeCand0, mergeCand1 };\n      BVT(\" gd=%u g0=%d g1=%d\", splitDir, int(mergeCand0), int(mergeCand1));\n", 1),
    (R, "  cu.mmvdMergeIdx.pos.baseIdx  = mvdBaseIdx;\n",
     "  cu.mmvdMergeIdx.pos.baseIdx  = mvdBaseIdx;\n  BVT(\" mv=%d,%d,%d\", mvdBaseIdx, mvdStep, mvdPosition);\n", 1),
    (R, "    inter_pred_idc( cu );\n",
     "    inter_pred_idc( cu );\n    if (cu.cs->slice->isInterB())\n    {\n      BVT(\" id=%d\", int(cu.interDir));\n    }\n", 1),
    (R, "    cu.affine      = m_binDecoder.decodeBin(Ctx::AffineFlag(ctxId));\n",
     "    cu.affine      = bvVal(\"af\", m_binDecoder.decodeBin(Ctx::AffineFlag(ctxId)));\n", 1),
    (R, "      cu.affineType = m_binDecoder.decodeBin(Ctx::AffineType(ctxId))",
     "      cu.affineType = bvVal(\"at\", m_binDecoder.decodeBin(Ctx::AffineType(ctxId)))", 1),
    (R, "  cu.smvdMode = m_binDecoder.decodeBin(Ctx::SmvdFlag()) ? 1 : 0;\n",
     "  cu.smvdMode = bvVal(\"sy\", m_binDecoder.decodeBin(Ctx::SmvdFlag())) ? 1 : 0;\n", 1),
    (R, "  int numRef  = cu.cs->slice->getNumRefIdx(eRefList);\n",
     "  int numRef  = cu.cs->slice->getNumRefIdx(eRefList);\n"
     "  struct BvRef { CodingUnit& c; RefPicList l; int n; ~BvRef() { if (n > 1) { BVT(\" rf%d=%d\", int(l), int(c.refIdx[l])); } } }"
     " bvRef{ cu, eRefList, numRef };\n", 1),
    (R, "  rMvd = Mv(horAbs, verAbs);\n", "  rMvd = Mv(horAbs, verAbs);\n  BVT(\" mvd=%d,%d\", horAbs, verAbs);\n", 1),
    (R, "  unsigned mvpIdx = m_binDecoder.decodeBin(Ctx::MVPIdx());\n",
     "  unsigned mvpIdx = bvVal(\"mp\", m_binDecoder.decodeBin(Ctx::MVPIdx()));\n", 1),
    (R, "  DTRACE( g_trace_ctx, D_SYNTAX, \"imv_mode() IMVFlag=%d\\n\", cu.imv );\n",
     "  BVT(\" iv=%d\", int(cu.imv));\n", 1),
    (R, "  DTRACE( g_trace_ctx, D_SYNTAX, \"affine_amvr_mode() IMVFlag=%d\\n\", cu.imv );\n",
     "  BVT(\" aiv=%d\", int(cu.imv));\n", 1),
    (R, "  cu.bcwIdx = (uint8_t) g_BcwParsingOrder[idx];\n",
     "  cu.bcwIdx = (uint8_t) g_BcwParsingOrder[idx];\n  BVT(\" bw=%u\", idx);\n", 1),
    # residual
    (R, "  cu.rootCbf = (m_binDecoder.decodeBin(Ctx::QtRootCbf()));\n",
     "  cu.rootCbf = (bvVal(\"rc\", m_binDecoder.decodeBin(Ctx::QtRootCbf())));\n", 1),
    (R, "  bool    sbtFlag = m_binDecoder.decodeBin(Ctx::SbtFlag(ctxIdx));\n",
     "  bool    sbtFlag = bvVal(\"sf\", m_binDecoder.decodeBin(Ctx::SbtFlag(ctxIdx)));\n", 1),
    (R, "  cu.setSbtPos( sbtPosFlag ? SBT_POS1 : SBT_POS0 );\n",
     "  cu.setSbtPos( sbtPosFlag ? SBT_POS1 : SBT_POS0 );\n  BVT(\" st=%d,%d\", int(cu.getSbtIdx()), int(sbtPosFlag));\n", 1),
    (R, "void CABACReader::transform_unit( TransformUnit& tu, CUCtx& cuCtx, Partitioner& partitioner, const int subTuCounter)\n{",
     COEFFS, 1),
    (R, "  const bool chromaCbfISP =\n",
     "  BVT(\" tu=%d,%d,%d,%d\", area.block(partitioner.chType).lumaPos().x, area.block(partitioner.chType).lumaPos().y,"
     " area.block(partitioner.chType).lumaSize().width, area.block(partitioner.chType).lumaSize().height);\n"
     "  const bool chromaCbfISP =\n", 1),
    (R, "  const bool cbf = m_binDecoder.decodeBin(ctxSet(ctxId)) != 0;\n",
     "  const bool cbf = m_binDecoder.decodeBin(ctxSet(ctxId)) != 0;\n  BVT(\" cb%d=%d\", int(area.compID), int(cbf));\n", 1),
    (R, "  qp = (int8_t)qpY;\n", "  qp = (int8_t)qpY;\n  BVT(\" dq=%d\", DQp);\n", 1),
    (R, "  cu.chromaQpAdj = cu.cs->chromaQpAdj = qpAdj;\n",
     "  cu.chromaQpAdj = cu.cs->chromaQpAdj = qpAdj;\n  BVT(\" co=%u\", qpAdj);\n", 1),
    (R, "    tu.jointCbCr = (m_binDecoder.decodeBin(Ctx::JointCbCrFlag(cbfMask - 1)) ? cbfMask : 0);\n",
     "    tu.jointCbCr = (m_binDecoder.decodeBin(Ctx::JointCbCrFlag(cbfMask - 1)) ? cbfMask : 0);\n"
     "    BVT(\" jc=%d\", int(tu.jointCbCr != 0));\n", 1),
    (R, "    tsFlag = m_binDecoder.decodeBin(Ctx::TransformSkipFlag(ctxIdx)) != 0;\n",
     "    tsFlag = m_binDecoder.decodeBin(Ctx::TransformSkipFlag(ctxIdx)) != 0;\n    BVT(\" ts%d=%d\", int(compID), tsFlag);\n", 1),
    (R, "    residual_coding(tu, COMPONENT_Y, cuCtx);\n",
     "    residual_coding(tu, COMPONENT_Y, cuCtx);\n    bvCoeffs(tu, COMPONENT_Y);\n", 1),
    (R, "        residual_coding(tu, compID, cuCtx);\n",
     "        residual_coding(tu, compID, cuCtx);\n        bvCoeffs(tu, compID);\n", 1),
    (R, "  cu.lfnstIdx = idxLFNST;\n", "  cu.lfnstIdx = idxLFNST;\n  BVT(\" lf=%u\", idxLFNST);\n", 1),
    (R, "  MtsType        mtsIdx = tu.mtsIdx[COMPONENT_Y];   // Transform skip flag has already been decoded\n",
     "  MtsType        mtsIdx = tu.mtsIdx[COMPONENT_Y];   // Transform skip flag has already been decoded\n  bool bvMts = false;\n", 1),
    (R, "    int symbol = m_binDecoder.decodeBin(Ctx::MTSIdx(ctxIdx));\n\n",
     "    bvMts = true;\n    int symbol = m_binDecoder.decodeBin(Ctx::MTSIdx(ctxIdx));\n\n", 1),
    (R, "  tu.mtsIdx[COMPONENT_Y] = mtsIdx;\n",
     "  tu.mtsIdx[COMPONENT_Y] = mtsIdx;\n  if (bvMts)\n  {\n"
     "    BVT(\" mx=%d\", mtsIdx == MtsType::DCT2_DCT2 ? 0 : int(mtsIdx) - int(MtsType::DST7_DST7) + 1);\n  }\n", 1),
]


def patch(vtm):
    lib = os.path.join(vtm, "source", "Lib")
    for path, anchor, replacement, n in EDITS:
        full = os.path.join(lib, path)
        text = open(full, encoding="latin-1").read()
        count = text.count(anchor)
        if count != n:
            sys.exit(f"{path}: anchor found {count} times, expected {n}:\n{anchor}")
        open(full, "w", encoding="latin-1").write(text.replace(anchor, replacement))


def trace(decoder, clip, pictures=None):
    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, "trace.txt")
        env = dict(os.environ, BITVUE_TRACE=out)
        run = subprocess.run([decoder, "-b", os.path.abspath(clip), "-o", os.path.join(tmp, "rec.yuv")],
                             cwd=tmp, env=env, stdout=subprocess.PIPE, text=True)
        lines = [l.strip() for l in open(out).read().split("\n") if l.strip()]
    pocs = None
    if pictures is not None:
        # keep the pictures (decoding order, from 0) asked for: a picture starts at a slice line
        # whose POC differs from the previous slice line's
        keep = {int(p) for p in pictures.split(",")}
        kept, k, poc, pocs = [], -1, None, []
        for line in lines:
            m = re.match(r"S (-?\d+) ", line)
            if m and m.group(1) != poc:
                k += 1
                poc = m.group(1)
                if k in keep:
                    pocs.append(poc)
            if k in keep:
                kept.append(line)
        lines = kept
    args = f" --pictures {pictures}" if pictures is not None else ""
    print(f"# scripts/vvc_vtm_trace_fixture.py trace <VTM 24.0 DecoderApp> {os.path.basename(clip)}{args}")
    if pocs is not None:
        # the POCs of the pictures kept, the only ones the test compares
        print(f"# pictures {','.join(pocs)}")
    if run.returncode != 0:
        if "signalled md5sum does not match" in run.stdout:
            # Every picture was parsed; a picture's reconstruction differs from its decoded
            # picture hash SEI (RASL pictures decoded without their CRA's leading references).
            print("# vtm: decoded picture hash mismatch (parse complete)")
        else:
            # The reference decoder gave up: the trace is what it parsed until then, its last
            # line cut where it stopped.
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
