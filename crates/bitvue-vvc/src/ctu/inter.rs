//! The inter prediction syntax of `coding_unit()` (H.266 7.3.11.5): `merge_data()`
//! (7.3.11.7), the AMVP syntax (IBC and inter, `ref_idx_lX`, `mvp_lX_flag`, AMVR, BCW) and
//! `mvd_coding()` (7.3.11.8).

use super::{CuMode, ParsedCu, Parser, Stop, R};
use crate::cabac_tables as ct;
use crate::slice::{PredWeightTable, SliceType};

impl<'a> Parser<'a> {
    /// `merge_data()` (7.3.11.7); returns `merge_subblock_flag` and `ciip_flag`.
    pub(super) fn merge_data(&mut self, cu: &mut ParsedCu) -> R<(bool, bool)> {
        let (w, h) = (cu.w, cu.h);
        let d = &self.d;
        if cu.mode == CuMode::Ibc {
            let mut idx = 0;
            if d.max_num_ibc_merge_cand > 1 {
                idx = self.tr_bins(d.max_num_ibc_merge_cand - 1, ct::MERGE_IDX, false)?;
            }
            self.tr("mi", idx);
            return Ok((false, false));
        }
        let (max_sub, max_merge, max_gpm) = (
            d.max_num_subblock_merge_cand,
            d.max_num_merge_cand,
            d.max_num_gpm_merge_cand,
        );
        let mut subblock = false;
        if max_sub > 0 && w >= 8 && h >= 8 {
            let inc = self.affine_inc(cu.x, cu.y)?;
            subblock = self.bin(ct::MERGE_SUBBLOCK_FLAG + inc)?;
            self.tr("sb", u8::from(subblock));
        }
        if subblock {
            let mut idx = 0;
            if max_sub > 1 {
                idx = self.tr_bins(max_sub - 1, ct::MERGE_SUBBLOCK_IDX, false)?;
            }
            self.tr("mi", idx);
            return Ok((true, false));
        }
        let sps = self.sps();
        let is_b = self.sh().sh_slice_type == SliceType::B;
        let ciip_ok = sps.sps_ciip_enabled_flag && !cu.skip && w * h >= 64;
        let gpm_ok = sps.sps_gpm_enabled_flag && is_b && w >= 8 && h >= 8 && w < 8 * h && h < 8 * w;
        let regular = if w < 128 && h < 128 && (ciip_ok || gpm_ok) {
            let r = self.bin(ct::REGULAR_MERGE_FLAG + usize::from(!cu.skip))?;
            self.tr("rg", u8::from(r));
            r
        } else {
            true
        };
        let mut ciip = false;
        if regular {
            let mmvd = sps.sps_mmvd_enabled_flag && {
                let m = self.bin(ct::MMVD_MERGE_FLAG)?;
                self.tr("mmf", u8::from(m));
                m
            };
            if mmvd {
                let base = if max_merge > 1 {
                    u8::from(self.bin(ct::MMVD_CAND_FLAG)?)
                } else {
                    0
                };
                let step = self.tr_bins(7, ct::MMVD_DISTANCE_IDX, false)?;
                let dir = self.bypass_bits(2)?;
                self.tr("mv", format_args!("{base},{step},{dir}"));
            } else {
                let mut idx = 0;
                if max_merge > 1 {
                    idx = self.tr_bins(max_merge - 1, ct::MERGE_IDX, false)?;
                }
                self.tr("mi", idx);
            }
        } else {
            ciip = if ciip_ok && gpm_ok && w < 128 && h < 128 {
                let c = self.bin(ct::CIIP_FLAG)?;
                self.tr("ci", u8::from(c));
                c
            } else {
                ciip_ok
            };
            if ciip {
                let mut idx = 0;
                if max_merge > 1 {
                    idx = self.tr_bins(max_merge - 1, ct::MERGE_IDX, false)?;
                }
                self.tr("mi", idx);
            } else {
                let dir = self.tb(63)?;
                let m0 = self.tr_bins(max_gpm.saturating_sub(1), ct::MERGE_IDX, false)?;
                let mut m1 = 0;
                if max_gpm > 2 {
                    m1 = self.tr_bins(max_gpm - 2, ct::MERGE_IDX, false)?;
                }
                if m1 >= m0 {
                    m1 += 1;
                }
                self.tr("gd", dir);
                self.tr("g0", m0);
                self.tr("g1", m1);
            }
        }
        Ok((false, ciip))
    }

    /// ctxInc of `merge_subblock_flag` and `inter_affine_flag` (9.3.4.2.2).
    pub(super) fn affine_inc(&self, x0: u32, y0: u32) -> R<usize> {
        let (l, t) = self.left_above(0, x0, y0)?;
        Ok(usize::from(l.is_some_and(|c| c.subblock_or_affine))
            + usize::from(t.is_some_and(|c| c.subblock_or_affine)))
    }

    /// `mvd_coding()` (7.3.11.8).
    pub(super) fn mvd_coding(&mut self) -> R<(i32, i32)> {
        let mut abs = [
            u32::from(self.bin(ct::ABS_MVD_GREATER0_FLAG)?),
            u32::from(self.bin(ct::ABS_MVD_GREATER0_FLAG)?),
        ];
        for a in &mut abs {
            if *a > 0 {
                *a += u32::from(self.bin(ct::ABS_MVD_GREATER1_FLAG)?);
            }
        }
        let mut out = [0i32; 2];
        for (o, a) in out.iter_mut().zip(abs) {
            if a > 0 {
                let mut v = a;
                if a == 2 {
                    v += self.limited_egk(1, 15, 17)?;
                }
                let v = v as i32;
                *o = if self.bypass()? { -v } else { v };
            }
        }
        self.tr("mvd", format_args!("{},{}", out[0], out[1]));
        Ok((out[0], out[1]))
    }

    /// The IBC AMVP branch of `coding_unit()`.
    pub(super) fn ibc_amvp(&mut self, cu: &mut ParsedCu) -> R<bool> {
        let mvd = self.mvd_coding()?;
        if self.d.max_num_ibc_merge_cand > 1 {
            let m = self.bin(ct::MVP_FLAG)?;
            self.tr("mp", u8::from(m));
        }
        let mut shift = 4;
        if self.sps().sps_amvr_enabled_flag && mvd != (0, 0) {
            // amvr_precision_idx, cMax 1, ctxInc 1.
            let idx = self.tr_bins(1, ct::AMVR_PRECISION_IDX + 1, true)?;
            self.tr("iv", 1 + idx);
            shift = 4 + 2 * idx;
        }
        cu.mvd[0] = Some((mvd.0 << shift, mvd.1 << shift));
        Ok(false)
    }

    /// The inter AMVP branch of `coding_unit()`; returns `inter_affine_flag`.
    pub(super) fn amvp(&mut self, cu: &mut ParsedCu) -> R<bool> {
        let (w, h) = (cu.w, cu.h);
        let sps = self.sps();
        let sh = self.sh();
        let ph = self.inp.ph;
        // inter_pred_idc: 0 PRED_L0, 1 PRED_L1, 2 PRED_BI.
        let mut pred = 0u32;
        if sh.sh_slice_type == SliceType::B {
            let bi = if w + h > 12 {
                let log2 = w.trailing_zeros() + h.trailing_zeros();
                self.bin(ct::INTER_PRED_IDC + (7 - ((1 + log2) >> 1)) as usize)?
            } else {
                false
            };
            pred = if bi {
                2
            } else {
                u32::from(self.bin(ct::INTER_PRED_IDC + 5)?)
            };
            self.tr("id", pred + 1);
        }
        let mut affine = false;
        let mut affine_type = false;
        if sps.sps_affine_enabled_flag && w >= 16 && h >= 16 {
            let inc = self.affine_inc(cu.x, cu.y)?;
            affine = self.bin(ct::INTER_AFFINE_FLAG + inc)?;
            self.tr("af", u8::from(affine));
            if sps.sps_6param_affine_enabled_flag && affine {
                affine_type = self.bin(ct::CU_AFFINE_TYPE_FLAG)?;
                self.tr("at", u8::from(affine_type));
            }
        }
        let num_cp = 1 + usize::from(affine) + usize::from(affine_type);
        let mut sym = false;
        if sps.sps_smvd_enabled_flag && !ph.ph_mvd_l1_zero_flag && pred == 2 && !affine {
            let s = self
                .d
                .ref_idx_sym
                .ok_or(Stop::UnknownParameter("RefIdxSymL0/L1"))?;
            if s[0] > -1 && s[1] > -1 {
                sym = self.bin(ct::SYM_MVD_FLAG)?;
                self.tr("sy", u8::from(sym));
            }
        }
        let mut ref_idx = [0usize; 2];
        let mut mvd: [[(i32, i32); 3]; 2] = [[(0, 0); 3]; 2];
        let mut nonzero = false;
        for lx in 0..2 {
            let used = if lx == 0 { pred != 1 } else { pred != 0 };
            if !used {
                continue;
            }
            let n = sh.num_ref_idx_active[lx];
            if n > 1 && !sym {
                ref_idx[lx] = self.ref_idx(n - 1)? as usize;
                self.tr(&format!("rf{lx}"), ref_idx[lx]);
            } else if sym {
                let s = self.d.ref_idx_sym.unwrap_or([0, 0]);
                ref_idx[lx] = s[lx].max(0) as usize;
            }
            if lx == 1 && ph.ph_mvd_l1_zero_flag && pred == 2 {
                // MvdL1 and MvdCpL1 are 0.
            } else {
                let l0 = mvd[0][0];
                for (j, m) in mvd[lx].iter_mut().take(num_cp).enumerate() {
                    *m = if lx == 1 && sym && j == 0 {
                        (-l0.0, -l0.1)
                    } else {
                        self.mvd_coding()?
                    };
                }
            }
            nonzero |= mvd[lx][..num_cp].iter().any(|m| *m != (0, 0));
            let m = self.bin(ct::MVP_FLAG)?;
            self.tr("mp", u8::from(m));
        }
        let mut shift = 2;
        let amvr = if affine {
            sps.sps_affine_amvr_enabled_flag
        } else {
            sps.sps_amvr_enabled_flag
        };
        if amvr && nonzero {
            let flag = self.bin(ct::AMVR_FLAG + usize::from(affine))?;
            // VTM's AMVR mode: 0 quarter sample, 1 full, 2 four (affine 1/16, 1), 3 half.
            let mut imv = 0;
            if flag {
                shift = if affine {
                    let idx = self.tr_bins(1, ct::AMVR_PRECISION_IDX + 2, true)?; // 0: 1/16, 1: 1
                    imv = 1 + idx;
                    4 * idx
                } else {
                    // amvr_precision_idx cMax 2: bins with ctxInc 0 and 1.
                    let mut idx = 0;
                    if self.bin(ct::AMVR_PRECISION_IDX)? {
                        idx = 1;
                        if self.bin(ct::AMVR_PRECISION_IDX + 1)? {
                            idx = 2;
                        }
                    }
                    imv = [3, 1, 2][idx];
                    [3, 4, 6][idx]
                };
            }
            self.tr(if affine { "aiv" } else { "iv" }, imv);
        }
        if pred == 2 && sps.sps_bcw_enabled_flag && w * h >= 256 {
            let pwt = if self.inp.pps.pps_wp_info_in_ph_flag {
                ph.pred_weight_table.as_ref()
            } else {
                sh.pred_weight_table.as_ref()
            };
            let weighted = |t: &PredWeightTable, lx: usize| {
                t.luma_weight_flag[lx].get(ref_idx[lx]) == Some(&true)
                    || t.chroma_weight_flag[lx].get(ref_idx[lx]) == Some(&true)
            };
            if !pwt.is_some_and(|t| weighted(t, 0) || weighted(t, 1)) {
                let nb = self
                    .d
                    .no_backward_pred
                    .ok_or(Stop::UnknownParameter("NoBackwardPredFlag"))?;
                let idx = self.tr_bins(if nb { 4 } else { 2 }, ct::BCW_IDX, false)?;
                self.tr("bw", idx);
            }
        }
        for lx in 0..2 {
            let used = if lx == 0 { pred != 1 } else { pred != 0 };
            if used {
                let m = mvd[lx][0];
                cu.mvd[lx] = Some((m.0 << shift, m.1 << shift));
                cu.ref_idx[lx] = u8::try_from(ref_idx[lx]).ok();
            }
        }
        Ok(affine)
    }

    /// `ref_idx_lX`: TR with cMax `c_max`, the first two bins context coded (ctxInc 0, 1).
    pub(super) fn ref_idx(&mut self, c_max: u32) -> R<u32> {
        let mut i = 0;
        while i < c_max.min(2) && self.bin(ct::REF_IDX + i as usize)? {
            i += 1;
        }
        if i == 2 {
            while i < c_max && self.bypass()? {
                i += 1;
            }
        }
        Ok(i)
    }
}
