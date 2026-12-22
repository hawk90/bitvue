//! The split decisions of `coding_tree()` (H.266 7.3.11.4): the allowed splits (6.4.1-2),
//! `split_cu_flag` ... `mtt_split_cu_binary_flag` (`split_mode`) and the `mode_constraint`
//! condition (`modeTypeCondition`).

use super::{AllowedSplits, ModeType, Node, Parser, Split, Tree, R};
use crate::cabac_tables as ct;
use bitvue_engine::ChromaFormat;

impl<'a> Parser<'a> {
    /// allowSplitQt/Bt/Tt (6.4.1-6.4.3).
    pub(super) fn allowed_splits(&self, n: &Node) -> AllowedSplits {
        let chroma = n.tree == Tree::DualChroma;
        let ci = usize::from(chroma);
        let d = &self.d;
        let mut a = AllowedSplits {
            qt: true,
            bth: true,
            btv: true,
            tth: true,
            ttv: true,
        };
        if n.mtt_depth > 0 || n.w <= d.min_qt[ci] {
            a.qt = false;
        }
        if chroma {
            let cw = n.w / d.sub_wc;
            let carea = cw * (n.h / d.sub_hc);
            if cw == 8 {
                a.ttv = false;
            } else if cw <= 4 {
                if cw == 4 {
                    a.btv = false;
                }
                a.qt = false;
            }
            if n.mode_type == ModeType::Intra {
                a = AllowedSplits::default();
            }
            if carea <= 32 {
                a.ttv = false;
                a.tth = false;
                if carea <= 16 {
                    a.btv = false;
                    a.bth = false;
                }
            }
        }
        if n.mode_type == ModeType::Inter {
            let area = n.w * n.h;
            if area == 32 {
                a.btv = false;
                a.bth = false;
            } else if area == 64 {
                a.ttv = false;
                a.tth = false;
            }
        }
        if n.w <= 2 * d.min_cb {
            a.ttv = false;
            if n.w <= d.min_cb {
                a.btv = false;
            }
        }
        if n.h <= 2 * d.min_cb {
            a.tth = false;
            if n.h <= d.min_cb {
                a.bth = false;
            }
        }
        if n.w > d.max_bt[ci] || n.h > d.max_bt[ci] {
            a.btv = false;
            a.bth = false;
        }
        let max_tt = d.max_tt[ci].min(64);
        if n.w > max_tt || n.h > max_tt {
            a.ttv = false;
            a.tth = false;
        }
        if u32::from(n.mtt_depth) >= d.max_mtt_depth[ci] + u32::from(n.depth_offset) {
            a.btv = false;
            a.bth = false;
            a.ttv = false;
            a.tth = false;
        }
        if n.x0 + n.w > d.pic_w {
            a.ttv = false;
            a.tth = false;
            if n.h > 64 {
                a.btv = false;
            }
            if n.y0 + n.h <= d.pic_h {
                a.bth = false;
            } else if n.w > d.min_qt[ci] {
                a.btv = false;
                a.bth = false;
            }
        }
        if n.y0 + n.h > d.pic_h {
            a.btv = false;
            a.ttv = false;
            a.tth = false;
            if n.w > 64 {
                a.bth = false;
            }
        }
        if n.mtt_depth > 0 && n.part_idx == 1 {
            match n.split {
                Split::TtVer => a.btv = false,
                Split::TtHor => a.bth = false,
                _ => {}
            }
        }
        if n.w <= 64 && n.h > 64 {
            a.btv = false;
        }
        if n.w > 64 && n.h <= 64 {
            a.bth = false;
        }
        a
    }

    /// `split_cu_flag` and the split mode syntax (7.3.11.4, ctxInc 9.3.4.2.2/9.3.4.2.3).
    pub(super) fn split_mode(&mut self, n: &Node, a: &AllowedSplits) -> R<Split> {
        let ch = usize::from(n.tree == Tree::DualChroma);
        let inside = n.x0 + n.w <= self.d.pic_w && n.y0 + n.h <= self.d.pic_h;
        let split_cu_flag = if (a.any_mtt() || a.qt) && inside {
            let (l, t) = self.left_above(ch, n.x0, n.y0)?;
            let allowed = u32::from(a.btv)
                + u32::from(a.bth)
                + u32::from(a.ttv)
                + u32::from(a.tth)
                + 2 * u32::from(a.qt);
            let inc = usize::from(l.is_some_and(|c| u32::from(c.h) < n.h))
                + usize::from(t.is_some_and(|c| u32::from(c.w) < n.w))
                + ((allowed - 1) / 2 * 3) as usize;
            self.bin(ct::SPLIT_CU_FLAG + inc)?
        } else {
            !inside
        };
        if !split_cu_flag {
            self.tr("sp", Split::None as u32);
            return Ok(Split::None);
        }
        let split_qt = if a.any_mtt() && a.qt {
            let (l, t) = self.left_above(ch, n.x0, n.y0)?;
            let inc = usize::from(l.is_some_and(|c| c.cqt_depth > n.cqt_depth))
                + usize::from(t.is_some_and(|c| c.cqt_depth > n.cqt_depth))
                + if n.cqt_depth >= 2 { 3 } else { 0 };
            self.bin(ct::SPLIT_QT_FLAG + inc)?
        } else {
            !a.any_mtt() || a.qt
        };
        if split_qt {
            self.tr("sp", Split::Qt as u32);
            return Ok(Split::Qt);
        }
        let vertical = if (a.bth || a.tth) && (a.btv || a.ttv) {
            let v = u32::from(a.btv) + u32::from(a.ttv);
            let h = u32::from(a.bth) + u32::from(a.tth);
            let inc = if v > h {
                4
            } else if v < h {
                3
            } else {
                let (l, t) = self.left_above(ch, n.x0, n.y0)?;
                match (l, t) {
                    (Some(l), Some(t)) => {
                        let da = n.w / u32::from(t.w).max(1);
                        let dl = n.h / u32::from(l.h).max(1);
                        if da == dl {
                            0
                        } else if da < dl {
                            1
                        } else {
                            2
                        }
                    }
                    _ => 0,
                }
            };
            self.bin(ct::MTT_SPLIT_CU_VERTICAL_FLAG + inc)?
        } else {
            !(a.bth || a.tth)
        };
        let binary = if (a.btv && a.ttv && vertical) || (a.bth && a.tth && !vertical) {
            let inc = 2 * usize::from(vertical) + usize::from(n.mtt_depth <= 1);
            self.bin(ct::MTT_SPLIT_CU_BINARY_FLAG + inc)?
        } else if !a.btv && !a.bth {
            false
        } else if !a.ttv && !a.tth {
            true
        } else if a.bth && a.ttv {
            !vertical
        } else {
            vertical
        };
        let split = match (vertical, binary) {
            (false, false) => Split::TtHor,
            (false, true) => Split::BtHor,
            (true, false) => Split::TtVer,
            (true, true) => Split::BtVer,
        };
        self.tr("sp", split as u32);
        Ok(split)
    }

    /// `modeTypeCondition` (7.4.11.4).
    pub(super) fn mode_type_condition(&self, n: &Node, split: Split) -> u8 {
        let fmt = self.sps().sps_chroma_format_idc;
        if (self.is_i() && self.sps().dual_tree.qtbtt_dual_tree_intra_flag)
            || n.mode_type != ModeType::All
            || fmt == ChromaFormat::Monochrome
            || fmt == ChromaFormat::Chroma444
        {
            return 0;
        }
        let area = n.w * n.h;
        let qt_or_tt = matches!(split, Split::Qt | Split::TtHor | Split::TtVer);
        let bt = matches!(split, Split::BtHor | Split::BtVer);
        let tt = matches!(split, Split::TtHor | Split::TtVer);
        if (area == 64 && qt_or_tt) || (area == 32 && bt) {
            return 1;
        }
        let c420 = fmt == ChromaFormat::Chroma420;
        if (area == 64 && bt && c420)
            || (area == 128 && tt && c420)
            || (n.w == 8 && split == Split::BtVer)
            || (n.w == 16 && split == Split::TtVer)
        {
            return 1 + u8::from(!self.is_i());
        }
        0
    }
}
