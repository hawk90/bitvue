//! The loop filter syntax of `coding_tree_unit()` (H.266 7.3.11.2-3): `sao()` and the ALF /
//! CC-ALF CTB syntax.

use super::{AlfCtb, Parser, Stop, R};
use crate::cabac_tables as ct;
use bitvue_engine::ChromaFormat;

impl<'a> Parser<'a> {
    /// `sao()` (7.3.11.3): everything bypass coded except the first bin of the merge flags
    /// and `sao_type_idx_*`; nothing of it feeds later contexts.
    pub(super) fn sao(&mut self, rx: u32, ry: u32) -> R<()> {
        let w = self.tiles.pic_width_in_ctbs;
        let addr = ry * w + rx;
        let mut merge_left = false;
        let mut merge_up = false;
        if rx > 0 && self.ctb_available(Some(addr - 1)) {
            merge_left = self.bin(ct::SAO_MERGE_FLAG)?;
        }
        if ry > 0 && !merge_left && self.ctb_available(Some(addr - w)) {
            merge_up = self.bin(ct::SAO_MERGE_FLAG)?;
        }
        if merge_left || merge_up {
            self.tr("sm", u8::from(merge_up));
            return Ok(());
        }
        let sh = self.sh();
        let comps = if self.sps().sps_chroma_format_idc == ChromaFormat::Monochrome {
            1
        } else {
            3
        };
        let offset_cmax = (1u32 << (u32::from(self.sps().bit_depth()).min(10) - 5)) - 1;
        let mut type_idx = [0u32; 3];
        let mut eo_class = 0;
        for c in 0..comps {
            let used = if c == 0 {
                sh.sh_sao_luma_used_flag
            } else {
                sh.sh_sao_chroma_used_flag
            };
            if !used {
                continue;
            }
            type_idx[c] = if c == 2 {
                type_idx[1]
            } else if !self.bin(ct::SAO_TYPE_IDX)? {
                0
            } else if !self.bypass()? {
                1
            } else {
                2
            };
            if type_idx[c] == 0 {
                continue;
            }
            let mut abs = [0i32; 4];
            for a in &mut abs {
                let mut v = 0;
                while v < offset_cmax && self.bypass()? {
                    v += 1;
                }
                *a = v as i32;
            }
            if type_idx[c] == 1 {
                for a in &mut abs {
                    if *a != 0 && self.bypass()? {
                        *a = -*a;
                    }
                }
                let band = self.bypass_bits(5)?;
                let [a, b, c2, d] = abs;
                self.tr(&format!("s{c}"), format_args!("4,{band},{a},{b},{c2},{d}"));
            } else {
                if c != 2 {
                    eo_class = self.bypass_bits(2)?;
                }
                let [a, b, c2, d] = abs;
                self.tr(
                    &format!("s{c}"),
                    format_args!("{eo_class},0,{a},{b},{},{}", -c2, -d),
                );
            }
        }
        Ok(())
    }

    /// The ALF and CC-ALF syntax of `coding_tree_unit()` (7.3.11.2).
    pub(super) fn alf_ctb(&mut self, addr: u32, rx: u32, ry: u32) -> R<()> {
        let sh = self.sh();
        let w = self.tiles.pic_width_in_ctbs;
        let left = (rx > 0 && self.ctb_available(Some(addr - 1))).then(|| addr - 1);
        let up = (ry > 0 && self.ctb_available(Some(addr - w))).then(|| addr - w);
        let nb = |p: &Self, a: Option<u32>| -> R<Option<AlfCtb>> {
            match a {
                None => Ok(None),
                Some(a) => p.alf[a as usize].map(Some).ok_or(Stop::UnknownNeighbour),
            }
        };
        let (l, u) = (nb(self, left)?, nb(self, up)?);
        let mut out = AlfCtb::default();
        let alf = &sh.alf;
        if alf.enabled_flag {
            let enabled = [true, alf.cb_enabled_flag, alf.cr_enabled_flag];
            for c in 0..3 {
                if !enabled[c] {
                    continue;
                }
                let inc = 3 * c
                    + usize::from(l.is_some_and(|a| a.ctb_flag[c]))
                    + usize::from(u.is_some_and(|a| a.ctb_flag[c]));
                out.ctb_flag[c] = self.bin(ct::ALF_CTB_FLAG + inc)?;
                self.tr(&format!("al{c}"), u8::from(out.ctb_flag[c]));
                if !out.ctb_flag[c] {
                    continue;
                }
                if c == 0 {
                    let n = alf.aps_id_luma.len() as u32;
                    let use_aps = n > 0 && self.bin(ct::ALF_USE_APS_FLAG)?;
                    let idx = if use_aps {
                        if n > 1 {
                            self.tb(n - 1)?
                        } else {
                            0
                        }
                    } else {
                        self.tb(15)?
                    };
                    self.tr("au", u8::from(use_aps));
                    self.tr("ai", idx);
                } else {
                    let aps = self
                        .inp
                        .alf_aps
                        .get(&alf.aps_id_chroma)
                        .ok_or(Stop::UnknownParameter("ALF APS of sh_alf_aps_id_chroma"))?;
                    let alts = aps.alf_chroma_num_alt_filters_minus1;
                    let alt = if alts > 0 {
                        self.tr_bins(alts, ct::ALF_CTB_FILTER_ALT_IDX + c - 1, true)?
                    } else {
                        0
                    };
                    self.tr(&format!("aa{c}"), alt);
                }
            }
        }
        if self.sps().alf.ccalf_enabled_flag {
            let cc = [
                (
                    alf.cc_cb_enabled_flag,
                    alf.cc_cb_aps_id,
                    ct::ALF_CTB_CC_CB_IDC,
                ),
                (
                    alf.cc_cr_enabled_flag,
                    alf.cc_cr_aps_id,
                    ct::ALF_CTB_CC_CR_IDC,
                ),
            ];
            for (i, (enabled, id, base)) in cc.into_iter().enumerate() {
                if !enabled {
                    continue;
                }
                let aps = self
                    .inp
                    .alf_aps
                    .get(&id)
                    .ok_or(Stop::UnknownParameter("ALF APS of sh_alf_cc_*_aps_id"))?;
                let filters = if i == 0 {
                    aps.alf_cc_cb_filters_signalled_minus1
                } else {
                    aps.alf_cc_cr_filters_signalled_minus1
                } + 1;
                let inc = usize::from(l.is_some_and(|a| a.cc_idc[i]))
                    + usize::from(u.is_some_and(|a| a.cc_idc[i]));
                let idc = self.tr_bins(filters, base + inc, false)?;
                self.tr(&format!("cc{}", i + 1), idc);
                out.cc_idc[i] = idc != 0;
            }
        }
        self.alf[addr as usize] = Some(out);
        Ok(())
    }
}
