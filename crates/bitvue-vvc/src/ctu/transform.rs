//! The residual syntax of a coding unit (H.266 7.3.11.5, 7.3.11.9, 7.3.11.10): the SBT
//! syntax, `transform_tree()` with its implicit splits (maximum transform size, ISP, SBT),
//! `transform_unit()` with the coded block flags, `cu_qp_delta_abs`/`_sign_flag` (and QpY,
//! 8.7.1), `cu_chroma_qp_offset_*`, `tu_joint_cbcr_residual_flag`, the residual blocks
//! (`residual`), then `lfnst_idx` and `mts_idx`.

use super::intra::isp_split_dim;
use super::residual::{Block, ResidualStats};
use super::{CuInfo, CuMode, Parser, Tree, R};
use crate::cabac_tables as ct;
use bitvue_engine::ChromaFormat;

/// One transform unit: its luma area (luma samples), its chroma blocks' size when it has
/// them, whether it is the SBT half or quarter without residual, its index in an ISP CU and
/// whether it is a transform tree split (`trDepth` > 0).
#[derive(Debug, Clone, Copy)]
struct Tu {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    chroma: Option<(u32, u32)>,
    no_residual: bool,
    split: bool,
}

/// What the residual blocks of a CU leave for `lfnst_idx` and `mts_idx` (VTM's CUCtx), and the
/// luma coded block flags of an ISP CU so far.
#[derive(Debug, Default)]
pub(super) struct CuResidual {
    pub stats: ResidualStats,
    /// A coded block of the CU is transform-skipped (or BDPCM).
    pub any_ts: bool,
    /// The first TU's luma block is transform-skipped.
    pub first_luma_ts: bool,
    prev_luma_cbf: bool,
    any_luma_cbf: bool,
}

impl Parser<'_> {
    /// `cu_sbt_flag` and the SBT type and position (7.3.11.5, VTM `sbt_mode`).
    pub(super) fn sbt_mode(&mut self, cu: &mut CuInfo) -> R<()> {
        let (w, h) = (cu.w, cu.h);
        let max_tb = self.d.max_tb;
        if !self.sps().sps_sbt_enabled_flag
            || cu.mode != CuMode::Inter
            || cu.ciip
            || w > max_tb
            || h > max_tb
        {
            return Ok(());
        }
        let (ver_half, hor_half, ver_quad, hor_quad) = (w >= 8, h >= 8, w >= 16, h >= 16);
        if !(ver_half || hor_half) {
            return Ok(());
        }
        let flag = self.bin(ct::CU_SBT_FLAG + usize::from(w * h <= 256))?;
        self.tr("sf", u8::from(flag));
        if !flag {
            return Ok(());
        }
        let quad =
            (ver_half || hor_half) && (ver_quad || hor_quad) && self.bin(ct::CU_SBT_QUAD_FLAG)?;
        let hor = if (quad && ver_quad && hor_quad) || (!quad && ver_half && hor_half) {
            let inc = if w == h {
                0
            } else if w < h {
                1
            } else {
                2
            };
            self.bin(ct::CU_SBT_HORIZONTAL_FLAG + inc)?
        } else {
            (quad && hor_quad) || (!quad && hor_half)
        };
        let pos = self.bin(ct::CU_SBT_POS_FLAG)?;
        let kind = match (hor, quad) {
            (false, false) => 1,
            (true, false) => 2,
            (false, true) => 3,
            (true, true) => 4,
        };
        cu.sbt = Some((kind, pos));
        self.tr("st", format_args!("{kind},{}", u8::from(pos)));
        Ok(())
    }

    /// The transform units of a CU in decoding order.
    fn transform_units(&self, cu: &CuInfo) -> Vec<Tu> {
        let chroma = cu.tree != Tree::DualLuma
            && self.sps().sps_chroma_format_idc != ChromaFormat::Monochrome;
        let (sw, sh) = (self.d.sub_wc, self.d.sub_hc);
        let cblk = |w: u32, h: u32| chroma.then_some((w / sw, h / sh));
        let mut out = Vec::new();
        if cu.isp != 0 && cu.tree != Tree::DualChroma {
            let vertical = cu.isp == 2;
            let part = isp_split_dim(cu.w, cu.h, vertical);
            let n = if vertical { cu.w } else { cu.h } / part;
            for k in 0..n {
                let (x, y, w, h) = if vertical {
                    (cu.x + k * part, cu.y, part, cu.h)
                } else {
                    (cu.x, cu.y + k * part, cu.w, part)
                };
                out.push(Tu {
                    x,
                    y,
                    w,
                    h,
                    chroma: if k + 1 == n { cblk(cu.w, cu.h) } else { None },
                    no_residual: false,
                    split: true,
                });
            }
        } else if let Some((kind, pos)) = cu.sbt {
            let (w, h) = (cu.w, cu.h);
            let (vertical, quarter) = (kind == 1 || kind == 3, kind >= 3);
            let full = if vertical { w } else { h };
            let first = match (quarter, pos) {
                (false, _) => full / 2,
                (true, false) => full / 4,
                (true, true) => 3 * full / 4,
            };
            for k in 0..2u32 {
                let (off, len) = if k == 0 {
                    (0, first)
                } else {
                    (first, full - first)
                };
                let (x, y, tw, th) = if vertical {
                    (cu.x + off, cu.y, len, h)
                } else {
                    (cu.x, cu.y + off, w, len)
                };
                out.push(Tu {
                    x,
                    y,
                    w: tw,
                    h: th,
                    chroma: cblk(tw, th),
                    no_residual: (k == 1) != pos,
                    split: true,
                });
            }
        } else {
            self.max_tb_split(cu.x, cu.y, cu.w, cu.h, false, &cblk, &mut out);
        }
        out
    }

    /// The implicit split of `transform_tree()` at `MaxTbSizeY` (7.3.11.9), in z order.
    #[allow(clippy::too_many_arguments)]
    fn max_tb_split(
        &self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        split: bool,
        cblk: &dyn Fn(u32, u32) -> Option<(u32, u32)>,
        out: &mut Vec<Tu>,
    ) {
        let max = self.d.max_tb;
        if w > max || h > max {
            if w > max && w > h {
                self.max_tb_split(x, y, w / 2, h, true, cblk, out);
                self.max_tb_split(x + w / 2, y, w / 2, h, true, cblk, out);
            } else {
                self.max_tb_split(x, y, w, h / 2, true, cblk, out);
                self.max_tb_split(x, y + h / 2, w, h / 2, true, cblk, out);
            }
            return;
        }
        out.push(Tu {
            x,
            y,
            w,
            h,
            chroma: cblk(w, h),
            no_residual: false,
            split,
        });
    }

    /// The residual syntax of a CU: its transform units, `lfnst_idx`, `mts_idx`.
    pub(super) fn cu_residual(&mut self, cu: &mut CuInfo) -> R<()> {
        let mut res = CuResidual::default();
        let tus = self.transform_units(cu);
        let n = tus.len();
        for (k, tu) in tus.into_iter().enumerate() {
            self.transform_unit(cu, &mut res, &tu, k, n)?;
        }
        self.lfnst_idx(cu, &res)?;
        self.mts_idx(cu, &res)
    }

    /// `transform_unit()` (7.3.11.10) of the `k`-th of the CU's `n` transform units.
    fn transform_unit(
        &mut self,
        cu: &CuInfo,
        res: &mut CuResidual,
        tu: &Tu,
        k: usize,
        n: usize,
    ) -> R<()> {
        self.tr("tu", format_args!("{},{},{},{}", tu.x, tu.y, tu.w, tu.h));
        let intra = cu.mode == CuMode::Intra;
        let sbt = cu.sbt.is_some();
        let (mut cb, mut cr) = (false, false);
        if tu.chroma.is_some() && !(sbt && tu.no_residual) {
            let bd = cu.bdpcm[1] != 0;
            cb = self.bin(ct::TU_CB_CODED_FLAG + usize::from(bd))?;
            self.tr("cb1", u8::from(cb));
            let inc = if bd { 2 } else { usize::from(cb) };
            cr = self.bin(ct::TU_CR_CODED_FLAG + inc)?;
            self.tr("cb2", u8::from(cr));
        }
        let sig_chroma = cb || cr;
        let mut cbf_y = false;
        if cu.tree != Tree::DualChroma {
            cbf_y = if !intra && !tu.split && !sig_chroma {
                true
            } else if sbt && tu.no_residual {
                false
            } else if sbt && !sig_chroma {
                true
            } else {
                let mut inferred = cu.act && intra && !tu.split && !sig_chroma;
                if cu.isp != 0 && k + 1 == n && !res.any_luma_cbf {
                    inferred = true;
                }
                if inferred {
                    true
                } else {
                    let inc = if cu.bdpcm[0] != 0 {
                        1
                    } else if cu.isp != 0 {
                        2 + usize::from(res.prev_luma_cbf)
                    } else {
                        0
                    };
                    let b = self.bin(ct::TU_Y_CODED_FLAG + inc)?;
                    self.tr("cb0", u8::from(b));
                    b
                }
            };
            res.prev_luma_cbf = cbf_y;
            res.any_luma_cbf |= cbf_y;
        }
        let cbf_chroma = tu.chroma.is_some() && sig_chroma;
        // cu_qp_delta_abs / _sign_flag
        if (cu.w > 64 || cu.h > 64 || cbf_y || cbf_chroma)
            && cu.tree != Tree::DualChroma
            && self.inp.pps.pps_cu_qp_delta_enabled_flag
            && !self.qs[0].dqp_coded
        {
            self.cu_qp_delta()?;
        }
        // cu_chroma_qp_offset_flag / _idx
        if cu.tree != Tree::DualLuma {
            let (cw, ch) = if cu.tree == Tree::Single {
                (cu.w, cu.h)
            } else {
                (cu.w / self.d.sub_wc, cu.h / self.d.sub_hc)
            };
            let qi = self.qg_idx(cu.tree);
            if self.sh().sh_cu_chroma_qp_offset_enabled_flag
                && (cw > 64 || ch > 64 || cbf_chroma)
                && !self.qs[qi].cqo_coded
            {
                let mut v = u32::from(self.bin(ct::CU_CHROMA_QP_OFFSET_FLAG)?);
                let len = u32::from(self.inp.pps.pps_chroma_qp_offset_list_len_minus1) + 1;
                if v == 1 && len > 1 {
                    v += self.tr_bins(len - 1, ct::CU_CHROMA_QP_OFFSET_IDX, true)?;
                }
                self.tr("co", v);
                self.qs[qi].cqo_coded = true;
            }
        }
        let mut joint = 0u8;
        if tu.chroma.is_some() && self.sps().sps_joint_cbcr_enabled_flag {
            let mask = 2 * u8::from(cb) + u8::from(cr);
            if (intra && mask != 0) || mask == 3 {
                let b = self.bin(ct::TU_JOINT_CBCR_RESIDUAL_FLAG + usize::from(mask) - 1)?;
                self.tr("jc", u8::from(b));
                if b {
                    joint = mask;
                }
            }
        }
        if cbf_y {
            let blk = Block {
                c: 0,
                w: tu.w,
                h: tu.h,
            };
            let ts = self.residual_block(cu, res, blk)?;
            if k == 0 {
                res.first_luma_ts = ts;
            }
        }
        if let Some((cw, ch)) = tu.chroma {
            for (c, coded) in [(1, cb), (2, cr && joint != 3)] {
                if coded {
                    self.residual_block(cu, res, Block { c, w: cw, h: ch })?;
                }
            }
        }
        Ok(())
    }

    /// `cu_qp_delta_abs` and `cu_qp_delta_sign_flag`, and QpY (8.7.1).
    fn cu_qp_delta(&mut self) -> R<()> {
        // Prefix: TR cMax 5, the first bin with ctxInc 0, the others 1; suffix EG0, bypass.
        let mut v = 0u32;
        while v < 5 && self.bin(ct::CU_QP_DELTA_ABS + usize::from(v > 0))? {
            v += 1;
        }
        if v == 5 {
            let mut k = 0;
            while k < 32 && self.bypass()? {
                k += 1;
            }
            let suffix = (1u64 << k) - 1 + u64::from(self.bypass_bits(k)?);
            v = v.saturating_add(u32::try_from(suffix).unwrap_or(u32::MAX));
        }
        let mut dqp = v.min(1 << 16) as i32;
        if dqp > 0 && self.bypass()? {
            dqp = -dqp;
        }
        self.tr("dq", dqp);
        let q = &mut self.qs[0];
        if dqp != 0 {
            let bd = self.inp.sps.qp_bd_offset();
            q.qp = (q.qp + dqp + 64 + 2 * bd).rem_euclid(64 + bd) - bd;
        }
        q.dqp_coded = true;
        Ok(())
    }

    /// `lfnst_idx` (7.3.11.5, VTM `residual_lfnst_mode`).
    fn lfnst_idx(&mut self, cu: &mut CuInfo, res: &CuResidual) -> R<()> {
        let sps = self.sps();
        let sep = cu.tree != Tree::Single;
        let (cw, ch) = (cu.w / self.d.sub_wc, cu.h / self.d.sub_hc);
        let max_tb = self.d.max_tb;
        let isp_ok = cu.isp == 0 || {
            let d = isp_split_dim(cu.w, cu.h, cu.isp == 2);
            if cu.isp == 2 {
                d >= 4 && cu.h >= 4
            } else {
                d >= 4 && cu.w >= 4
            }
        };
        if !isp_ok
            || (sps.sps_lfnst_enabled_flag
                && cu.mode == CuMode::Intra
                && cu.mip
                && !(cu.w >= 16 && cu.h >= 16))
            || (cu.tree == Tree::DualChroma && cw.min(ch) < 4)
            || cu.w > max_tb
            || cu.h > max_tb
            || !sps.sps_lfnst_enabled_flag
            || cu.mode != CuMode::Intra
        {
            return Ok(());
        }
        let st = &res.stats;
        let (luma, chroma) = match cu.tree {
            Tree::Single => (true, true),
            Tree::DualLuma => (true, false),
            Tree::DualChroma => (false, true),
        };
        let corner = (luma && st.violates_lfnst[0]) || (chroma && st.violates_lfnst[1]);
        if (!st.lfnst_last_scan_pos && cu.isp == 0) || corner || res.any_ts {
            return Ok(());
        }
        let mut idx = u8::from(self.bin(ct::LFNST_IDX + usize::from(sep))?);
        if idx == 1 {
            idx += u8::from(self.bin(ct::LFNST_IDX + 2)?);
        }
        cu.lfnst = idx;
        self.tr("lf", idx);
        Ok(())
    }

    /// `mts_idx` (7.3.11.5, VTM `mts_idx`).
    fn mts_idx(&mut self, cu: &CuInfo, res: &CuResidual) -> R<()> {
        let sps = self.sps();
        let max_ts = self.d.max_ts;
        let explicit = match cu.mode {
            CuMode::Intra => sps.sps_explicit_mts_intra_enabled_flag,
            CuMode::Inter => sps.sps_explicit_mts_inter_enabled_flag,
            _ => false,
        };
        let allowed = cu.tree != Tree::DualChroma
            && explicit
            && cu.w <= 32
            && cu.h <= 32
            && cu.isp == 0
            && cu.sbt.is_none()
            && !(cu.bdpcm[0] != 0 && cu.w <= max_ts && cu.h <= max_ts);
        let st = &res.stats;
        if !allowed
            || st.violates_mts
            || !st.mts_last_scan_pos
            || cu.lfnst != 0
            || res.first_luma_ts
        {
            return Ok(());
        }
        let mut idx = 0u8;
        if self.bin(ct::MTS_IDX)? {
            idx = 1;
            while idx < 4 && self.bin(ct::MTS_IDX + usize::from(idx))? {
                idx += 1;
            }
        }
        self.tr("mx", idx);
        Ok(())
    }
}
