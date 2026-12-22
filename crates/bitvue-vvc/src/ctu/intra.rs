//! The intra prediction syntax of `coding_unit()` (H.266 7.3.11.5): `cu_act_enabled_flag`,
//! `intra_bdpcm_*`, `intra_mip_*`, `intra_luma_ref_idx`, `intra_subpartitions_*`, the luma MPM
//! syntax, `cclm_mode_*` and `intra_chroma_pred_mode`. The modes themselves (MPM list, 8.4.2)
//! are not derived: nothing later in the parse depends on them.

use super::{CuInfo, Parser, Split, Stop, Tree, R};
use crate::cabac_tables as ct;
use bitvue_engine::ChromaFormat;

/// `MaxTbSizeY` / `MinTbSizeY` aside, the ISP sub-partition size along the split (VTM
/// `getISPSplitDim`, Table 7.? of `NumIntraSubPartitions`): a quarter, at least 16 samples.
pub(super) fn isp_split_dim(w: u32, h: u32, vertical: bool) -> u32 {
    let (split, other) = if vertical { (w, h) } else { (h, w) };
    let factor = if other < 16 {
        16 >> other.trailing_zeros()
    } else {
        1
    };
    (split >> 2).max(factor)
}

/// `series` with `split` recorded at `depth` (3 bits a level; levels past the tenth, deeper
/// than any CTU allows and than [`split_at`] is asked for, are dropped).
pub(super) fn push_split(series: u32, depth: u8, split: Split) -> u32 {
    if depth < 10 {
        series | (split as u32) << (3 * u32::from(depth))
    } else {
        series
    }
}

/// The split of a CU at `depth` from the CTU root, from its split series (none at its own
/// depth and below).
pub(super) fn split_at(series: u32, cu_depth: u8, depth: u8) -> u32 {
    if depth >= cu_depth || depth >= 10 {
        Split::None as u32
    } else {
        (series >> (3 * u32::from(depth))) & 7
    }
}

impl Parser<'_> {
    fn chroma_present(&self) -> bool {
        self.sps().sps_chroma_format_idc != ChromaFormat::Monochrome
    }

    /// `cu_act_enabled_flag` of a single tree CU (an intra one before its prediction syntax,
    /// an inter or IBC one with `cu_coded_flag`).
    pub(super) fn act_flag(&mut self, cu: &mut CuInfo) -> R<()> {
        if self.sps().sps_act_enabled_flag && cu.tree == Tree::Single {
            cu.act = self.bin(ct::CU_ACT_ENABLED_FLAG)?;
            self.tr("act", u8::from(cu.act));
        }
        Ok(())
    }

    /// `intra_bdpcm_luma/chroma_flag` and `_dir_flag` of component type `c` (0 luma).
    fn bdpcm(&mut self, cu: &mut CuInfo, c: usize) -> R<()> {
        let max_ts = self.d.max_ts;
        let (w, h) = if c == 0 {
            (cu.w, cu.h)
        } else {
            (cu.w / self.d.sub_wc, cu.h / self.d.sub_hc)
        };
        if !self.sps().sps_bdpcm_enabled_flag || w > max_ts || h > max_ts || (c == 1 && cu.act) {
            return Ok(());
        }
        let (flag, dir) = if c == 0 {
            (ct::INTRA_BDPCM_LUMA_FLAG, ct::INTRA_BDPCM_LUMA_DIR_FLAG)
        } else {
            (ct::INTRA_BDPCM_CHROMA_FLAG, ct::INTRA_BDPCM_CHROMA_DIR_FLAG)
        };
        let mode = if self.bin(flag)? {
            1 + u8::from(self.bin(dir)?)
        } else {
            0
        };
        cu.bdpcm[c] = mode;
        self.tr(&format!("bd{c}"), mode);
        Ok(())
    }

    /// The intra prediction syntax of a CU.
    pub(super) fn intra_pred(&mut self, cu: &mut CuInfo) -> R<()> {
        if cu.tree != Tree::DualChroma {
            self.bdpcm(cu, 0)?;
            if cu.bdpcm[0] == 0 {
                self.intra_luma(cu)?;
            }
        }
        if cu.tree != Tree::DualLuma && self.chroma_present() {
            self.bdpcm(cu, 1)?;
            if cu.bdpcm[1] == 0 && !cu.act {
                self.intra_chroma(cu)?;
            }
        }
        Ok(())
    }

    fn intra_luma(&mut self, cu: &mut CuInfo) -> R<()> {
        let sps = self.sps();
        let (w, h) = (cu.w, cu.h);
        if sps.sps_mip_enabled_flag {
            let inc = if w > 2 * h || h > 2 * w {
                3
            } else {
                let (l, t) = self.left_above(0, cu.x, cu.y)?;
                usize::from(l.is_some_and(|c| c.mip)) + usize::from(t.is_some_and(|c| c.mip))
            };
            cu.mip = self.bin(ct::INTRA_MIP_FLAG + inc)?;
            self.tr("mip", u8::from(cu.mip));
            if cu.mip {
                let transposed = self.bypass()?;
                let modes = if w == 4 && h == 4 {
                    16
                } else if w == 4 || h == 4 || (w == 8 && h == 8) {
                    8
                } else {
                    6
                };
                let mode = self.tb(modes - 1)?;
                self.tr("mt", u8::from(transposed));
                self.tr("mm", mode);
                return Ok(());
            }
        }
        if sps.sps_mrl_enabled_flag && cu.y & ((1 << self.d.ctb_log2) - 1) != 0 {
            cu.mrl = if !self.bin(ct::INTRA_LUMA_REF_IDX)? {
                0
            } else if !self.bin(ct::INTRA_LUMA_REF_IDX + 1)? {
                1
            } else {
                2
            };
            self.tr("mrl", cu.mrl);
        }
        let max_tb = self.d.max_tb;
        let isp_ok = w.trailing_zeros() + h.trailing_zeros() > 4 && w <= max_tb && h <= max_tb;
        if cu.mrl == 0 && sps.sps_isp_enabled_flag && isp_ok && !cu.act {
            cu.isp = if !self.bin(ct::INTRA_SUBPARTITIONS_MODE_FLAG)? {
                0
            } else {
                1 + u8::from(self.bin(ct::INTRA_SUBPARTITIONS_SPLIT_FLAG)?)
            };
            self.tr("isp", cu.isp);
        }
        let mpm = cu.mrl != 0 || {
            let m = self.bin(ct::INTRA_LUMA_MPM_FLAG)?;
            self.tr("mpm", u8::from(m));
            m
        };
        if mpm {
            let mut idx = if cu.mrl == 0 {
                u32::from(self.bin(ct::INTRA_LUMA_NOT_PLANAR_FLAG + usize::from(cu.isp == 0))?)
            } else {
                1
            };
            // intra_luma_mpm_idx: TR cMax 4, bypass.
            while (1..5).contains(&idx) && self.bypass()? {
                idx += 1;
            }
            self.tr("pi", idx);
        } else {
            let rem = self.tb(60)?;
            self.tr("pr", rem);
        }
        Ok(())
    }

    /// Whether CCLM is allowed (VTM `checkCCLMAllowed`, `CclmEnabled` of 7.4.12.5): always
    /// but for the chroma CUs of a dual tree with 64 or 128 CTBs, where the 64x64 chroma node
    /// must be split in four (or horizontally then vertically) or not at all (or horizontally
    /// only once) and the collocated 64x64 luma node split in four or not split without ISP.
    fn cclm_allowed(&self, cu: &CuInfo) -> R<bool> {
        if !self.d.dual_i || self.d.ctb_log2 <= 5 {
            return Ok(true);
        }
        let d64 = u8::from(self.d.ctb_log2 == 7);
        let s1 = split_at(cu.series, cu.depth, d64);
        let s2 = split_at(cu.series, cu.depth, d64 + 1);
        let (qt, bth, btv, none) = (
            Split::Qt as u32,
            Split::BtHor as u32,
            Split::BtVer as u32,
            Split::None as u32,
        );
        let allow = s1 == qt || (s1 == bth && s2 == btv) || s1 == none || (s1 == bth && s2 == none);
        if !allow {
            return Ok(false);
        }
        let l = self.cells[0][(cu.y as usize / 4) * self.w4 + cu.x as usize / 4];
        if !l.known {
            return Err(Stop::UnknownNeighbour);
        }
        Ok(if l.w < 64 || l.h < 64 {
            split_at(l.series, l.depth, d64) == qt
        } else {
            !(l.w == 64 && l.h == 64 && l.isp)
        })
    }

    fn intra_chroma(&mut self, cu: &mut CuInfo) -> R<()> {
        if self.sps().sps_cclm_enabled_flag && self.cclm_allowed(cu)? {
            let cclm = self.bin(ct::CCLM_MODE_FLAG)?;
            self.tr("cf", u8::from(cclm));
            if cclm {
                let idx = if self.bin(ct::CCLM_MODE_IDX)? {
                    1 + u8::from(self.bypass()?)
                } else {
                    0
                };
                self.tr("cl", idx);
                return Ok(());
            }
        }
        let mode = if !self.bin(ct::INTRA_CHROMA_PRED_MODE)? {
            4
        } else {
            self.bypass_bits(2)?
        };
        self.tr("cm", mode);
        Ok(())
    }
}
