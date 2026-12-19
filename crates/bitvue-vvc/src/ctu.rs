//! `slice_data()` (H.266 7.3.11.1) of one slice, parsed with the CABAC of 9.3 as far as this
//! crate implements the syntax: `coding_tree_unit()` (7.3.11.2) with `sao()` (7.3.11.3) and the
//! ALF/CC-ALF CTB syntax, `coding_tree()` (7.3.11.4) with every split, `dual_tree_implicit_qt_split()`
//! (7.3.11.3) and `mode_constraint`, and of each `coding_unit()` (7.3.11.5) the prediction mode
//! (`cu_skip_flag`, `pred_mode_flag`, `pred_mode_ibc_flag`, `pred_mode_plt_flag`), `merge_data()`
//! (7.3.11.7), the AMVP syntax with `mvd_coding()` (7.3.11.8) and `cu_coded_flag`.
//!
//! What is not implemented ends the parse of the substream at that point: the intra
//! prediction syntax and palette coding of an intra/palette CU, and `transform_tree()`
//! (residuals) of any CU with `cu_coded_flag` 1. The CU whose prediction mode was read is
//! still reported, the rest of the substream is not; a CTU whose syntax was not read to its
//! end is incomplete. A neighbour that the context selection (9.3.4.2) needs but that lies in
//! such an unparsed area stops the parse the same way, and so does a WPP row whose
//! synchronization CTU (9.3.1, the CTU above) was not completed. A new substream (tile,
//! WPP row) starts again from its entry point.

use crate::aps::AlfAps;
use crate::cabac::{ArithDecoder, Context};
use crate::cabac_tables as ct;
use crate::pps::{Pps, TileLayout};
use crate::slice::{PictureHeader, PredWeightTable, SliceHeader, SliceType};
use crate::sps::{sub_width_height_c, Sps};
use bitvue_engine::ChromaFormat;
use std::collections::HashMap;

/// `CuPredMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CuMode {
    Inter,
    Intra,
    Ibc,
    Palette,
}

/// `treeType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tree {
    Single,
    DualLuma,
    DualChroma,
}

/// `modeType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModeType {
    All,
    Intra,
    Inter,
}

/// The split of a coding tree node (`SplitMode`, Table 7.?/`MttSplitMode`), or none for the
/// CTU root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    None,
    Qt,
    BtHor,
    BtVer,
    TtHor,
    TtVer,
}

/// One coding unit whose prediction mode was parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedCu {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub tree: Tree,
    pub cqt_depth: u8,
    pub mtt_depth: u8,
    /// The split of the parent node that produced this CU.
    pub split: Split,
    pub mode: CuMode,
    pub skip: bool,
    /// `general_merge_flag`.
    pub merge: bool,
    /// `MvdL0`/`MvdL1` (after `AmvrShift`, 1/16 sample) of an AMVP CU; IBC uses L0. Both
    /// `None` when the parse stopped before the end of the CU's prediction syntax.
    pub mvd: [Option<(i32, i32)>; 2],
}

/// One CTU of the slice: the CUs parsed in it and whether its syntax was read to its end
/// (and, for the last CTU of a substream, the substream's terminating bit checked).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedCtu {
    pub addr: u32,
    pub cus: Vec<ParsedCu>,
    pub complete: bool,
    /// Why the parse stopped in this CTU, when it did (the later CTUs of the substream are
    /// not parsed and carry no reason).
    pub stop: Option<Stop>,
}

/// Why the parse of a substream stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The data ran out, or an arithmetic decoder could not start (truncated or corrupt).
    Data,
    /// Syntax this parser does not implement (intra, palette, residual coding).
    Unsupported(&'static str),
    /// A neighbour or synchronization point that was itself not parsed.
    UnknownNeighbour,
    /// A value the parameter sets do not determine (missing APS, unknown reference POC).
    UnknownParameter(&'static str),
    /// The substream did not end with the 1 bit of 7.3.11.1, or not where its data ends (the
    /// next entry point, or the slice's trailing bits): its CUs were dropped.
    Desync,
    /// No entry point, and the previous substream was not parsed to its end.
    NoStart,
}

impl Stop {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Stop::Data => "data ended or arithmetic decoder could not start",
            Stop::Unsupported(s) | Stop::UnknownParameter(s) => s,
            Stop::UnknownNeighbour => "neighbour or WPP synchronization CTU not parsed",
            Stop::Desync => "substream does not end with its terminating bit where its data ends",
            Stop::NoStart => "no entry point and the previous substream not parsed to its end",
        }
    }
}

type R<T> = Result<T, Stop>;

/// The parameter sets of the slice's picture.
pub(crate) struct SliceInput<'a> {
    pub sps: &'a Sps,
    pub pps: &'a Pps,
    pub ph: &'a PictureHeader,
    pub sh: &'a SliceHeader,
    pub alf_aps: &'a HashMap<u8, AlfAps>,
}

/// What a CU leaves for the context selection of later CUs (9.3.4.2), per 4x4 luma block
/// and channel type.
#[derive(Debug, Clone, Copy, Default)]
struct Cell {
    known: bool,
    w: u16,
    h: u16,
    cqt_depth: u8,
    mode: Option<CuMode>,
    skip: bool,
    /// `merge_subblock_flag || inter_affine_flag`.
    subblock_or_affine: bool,
}

/// ALF CTB syntax of a parsed CTU, for the context of its right and lower neighbours.
#[derive(Debug, Clone, Copy, Default)]
struct AlfCtb {
    ctb_flag: [bool; 3],
    cc_idc: [bool; 2],
}

#[derive(Debug, Clone, Copy, Default)]
struct AllowedSplits {
    qt: bool,
    bth: bool,
    btv: bool,
    tth: bool,
    ttv: bool,
}

impl AllowedSplits {
    fn any_mtt(&self) -> bool {
        self.bth || self.btv || self.tth || self.ttv
    }
}

/// Slice-level derived values (7.4.8 and the SPS/PH semantics they use).
struct Derived {
    pic_w: u32,
    pic_h: u32,
    ctb_log2: u32,
    min_cb: u32,
    /// `[luma or single tree, DUAL_TREE_CHROMA]`.
    min_qt: [u32; 2],
    max_bt: [u32; 2],
    max_tt: [u32; 2],
    max_mtt_depth: [u32; 2],
    max_num_merge_cand: u32,
    max_num_ibc_merge_cand: u32,
    max_num_gpm_merge_cand: u32,
    max_num_subblock_merge_cand: u32,
    /// `RefIdxSymL0`/`L1`, `None` where the reference POCs are not known.
    ref_idx_sym: Option<[i32; 2]>,
    /// `NoBackwardPredFlag`, `None` where not known.
    no_backward_pred: Option<bool>,
    sub_wc: u32,
    sub_hc: u32,
}

fn derive(inp: &SliceInput) -> Derived {
    let (sps, pps, ph, sh) = (inp.sps, inp.pps, inp.ph, inp.sh);
    let min_cb_log2 = u32::from(sps.sps_log2_min_luma_coding_block_size_minus2) + 2;
    let p = &ph.partition;
    let (min_qt, max_bt, max_tt, max_mtt_depth) = if sh.sh_slice_type == SliceType::I {
        let qt = [
            min_cb_log2 + p.log2_diff_min_qt_min_cb_intra_slice_luma,
            min_cb_log2 + p.log2_diff_min_qt_min_cb_intra_slice_chroma,
        ];
        (
            qt.map(|q| 1 << q.min(31)),
            [
                1u32 << (qt[0] + p.log2_diff_max_bt_min_qt_intra_slice_luma).min(31),
                1u32 << (qt[1] + p.log2_diff_max_bt_min_qt_intra_slice_chroma).min(31),
            ],
            [
                1u32 << (qt[0] + p.log2_diff_max_tt_min_qt_intra_slice_luma).min(31),
                1u32 << (qt[1] + p.log2_diff_max_tt_min_qt_intra_slice_chroma).min(31),
            ],
            [
                p.max_mtt_hierarchy_depth_intra_slice_luma,
                p.max_mtt_hierarchy_depth_intra_slice_chroma,
            ],
        )
    } else {
        let qt = min_cb_log2 + p.log2_diff_min_qt_min_cb_inter_slice;
        (
            [1 << qt.min(31); 2],
            [1u32 << (qt + p.log2_diff_max_bt_min_qt_inter_slice).min(31); 2],
            [1u32 << (qt + p.log2_diff_max_tt_min_qt_inter_slice).min(31); 2],
            [p.max_mtt_hierarchy_depth_inter_slice; 2],
        )
    };
    let max_num_merge_cand = sps.max_num_merge_cand();
    let max_num_gpm_merge_cand = if !sps.sps_gpm_enabled_flag {
        0
    } else if max_num_merge_cand >= 3 {
        max_num_merge_cand
            .saturating_sub(u32::from(sps.sps_max_num_merge_cand_minus_max_num_gpm_cand))
    } else {
        2
    };
    let max_num_subblock_merge_cand = if sps.sps_affine_enabled_flag {
        5u32.saturating_sub(u32::from(sps.sps_five_minus_max_num_subblock_merge_cand))
    } else {
        u32::from(sps.sps_sbtmvp_enabled_flag && ph.ph_temporal_mvp_enabled_flag)
    };
    let (ref_idx_sym, no_backward_pred) = ref_pocs(inp);
    let (sub_wc, sub_hc) = sub_width_height_c(sps.sps_chroma_format_idc);
    Derived {
        pic_w: pps.pps_pic_width_in_luma_samples,
        pic_h: pps.pps_pic_height_in_luma_samples,
        ctb_log2: sps.ctb_log2_size(),
        min_cb: 1 << min_cb_log2,
        min_qt,
        max_bt,
        max_tt,
        max_mtt_depth,
        max_num_merge_cand,
        max_num_ibc_merge_cand: 6u32
            .saturating_sub(u32::from(sps.sps_six_minus_max_num_ibc_merge_cand)),
        max_num_gpm_merge_cand,
        max_num_subblock_merge_cand,
        ref_idx_sym,
        no_backward_pred,
        sub_wc,
        sub_hc,
    }
}

/// `RefIdxSymL0/L1` (7.4.8, the closest short-term references before and after the current
/// picture) and `NoBackwardPredFlag` (8.5.? : no reference after the current picture), from
/// the POC differences of the active reference entries (8.3.2). Short-term and inter-layer
/// entries are relative to the current POC; a long-term entry without
/// `delta_poc_msb_cycle_present_flag` is not, so the values it decides are `None`.
fn ref_pocs(inp: &SliceInput) -> (Option<[i32; 2]>, Option<bool>) {
    let (sps, sh, ph) = (inp.sps, inp.sh, inp.ph);
    if sh.sh_slice_type == SliceType::I {
        return (Some([-1, -1]), Some(true));
    }
    let Some(rpl) = sh.ref_pic_lists.as_ref() else {
        return (None, None);
    };
    let max_lsb = i64::from(sps.max_poc_lsb());
    let poc_lsb = i64::from(ph.ph_pic_order_cnt_lsb);
    let weighted = sps.sps_weighted_pred_flag || sps.sps_weighted_bipred_flag;
    // Per list: (POC - current POC, long-term) of each active entry.
    let mut lists: [Vec<(Option<i64>, bool)>; 2] = [Vec::new(), Vec::new()];
    for (lx, out) in lists.iter_mut().enumerate() {
        let st = &rpl.lists[lx];
        let mut base = 0i64;
        let mut lt_j = 0usize;
        let mut prev_msb = 0i64;
        for (i, e) in st.entries.iter().enumerate() {
            let v = if e.inter_layer_ref_pic_flag {
                (Some(0), true)
            } else if e.st_ref_pic_flag {
                let abs = i64::from(e.abs_delta_poc_st) + i64::from(!(weighted && i != 0));
                base += if e.strp_entry_sign_flag { -abs } else { abs };
                (Some(base), false)
            } else {
                let lsb = if st.ltrp_in_header_flag {
                    rpl.poc_lsb_lt[lx].get(lt_j).copied().map(i64::from)
                } else {
                    e.rpls_poc_lsb_lt.map(i64::from)
                };
                let present = rpl.delta_poc_msb_cycle_present_flag[lx].get(lt_j) == Some(&true);
                let rel = if present {
                    let d = i64::from(rpl.delta_poc_msb_cycle_lt[lx][lt_j]) + prev_msb;
                    prev_msb = d;
                    lsb.map(|l| l - d * max_lsb - poc_lsb)
                } else {
                    None
                };
                lt_j += 1;
                (rel, true)
            };
            out.push(v);
        }
        out.truncate(sh.num_ref_idx_active[lx] as usize);
    }
    let no_backward = lists
        .iter()
        .flatten()
        .try_fold(true, |acc, (d, _)| d.map(|d| acc && d <= 0));
    if sh.sh_slice_type != SliceType::B {
        return (Some([-1, -1]), no_backward);
    }
    // ffmpeg/VTM order: closest forward in L0 and backward in L1, else the reverse.
    let find = |lx: usize, forward: bool| -> i32 {
        let mut idx = -1i32;
        let mut best = 0i64;
        for (i, (d, lt)) in lists[lx].iter().enumerate() {
            let (Some(d), false) = (d, lt) else { continue };
            let diff = -d; // current - reference
            let better = if forward {
                diff > 0 && (idx < 0 || diff < best)
            } else {
                diff < 0 && (idx < 0 || diff > best)
            };
            if better {
                idx = i as i32;
                best = diff;
            }
        }
        idx
    };
    let mut sym = [find(0, true), find(1, false)];
    if sym[0] < 0 || sym[1] < 0 {
        sym = [find(0, false), find(1, true)];
    }
    (Some(sym), no_backward)
}

/// Parser state of one slice.
struct Parser<'a> {
    inp: &'a SliceInput<'a>,
    d: Derived,
    tiles: TileLayout,
    dec: Option<ArithDecoder<'a>>,
    ctx: Vec<Context>,
    w4: usize,
    cells: [Vec<Cell>; 2],
    /// Per CTB of the picture: in this slice.
    in_slice: Vec<bool>,
    alf: Vec<Option<AlfCtb>>,
    cur_ctb: u32,
    cus: Vec<ParsedCu>,
}

fn ctx_init(init_type: usize, qp: i32) -> Vec<Context> {
    (0..ct::NUM_CTX)
        .map(|i| Context::new(ct::INIT_VALUE[init_type][i], ct::SHIFT_IDX[i], qp))
        .collect()
}

impl<'a> Parser<'a> {
    /// The parser of the slice whose CTBs are `addrs`; `None` for a picture larger than the
    /// highest level allows (A.4.1, `MaxLumaPs` 80 216 064), which bounds the neighbour map.
    fn new(inp: &'a SliceInput<'a>, addrs: &[u32]) -> Option<Self> {
        let d = derive(inp);
        if u64::from(d.pic_w) * u64::from(d.pic_h) > 80_216_064 {
            return None;
        }
        let tiles = inp.pps.tile_layout(inp.sps);
        let pic_ctbs = (tiles.pic_width_in_ctbs * tiles.pic_height_in_ctbs) as usize;
        let mut in_slice = vec![false; pic_ctbs];
        for &a in addrs {
            if let Some(s) = in_slice.get_mut(a as usize) {
                *s = true;
            }
        }
        let w4 = d.pic_w.div_ceil(4) as usize;
        let h4 = d.pic_h.div_ceil(4) as usize;
        let sh = inp.sh;
        let init_type = ct::init_type(sh.sh_slice_type, sh.sh_cabac_init_flag);
        Some(Parser {
            inp,
            d,
            tiles,
            dec: None,
            ctx: ctx_init(init_type, sh.slice_qp_y),
            w4,
            cells: [
                vec![Cell::default(); w4 * h4],
                vec![Cell::default(); w4 * h4],
            ],
            in_slice,
            alf: vec![None; pic_ctbs],
            cur_ctb: 0,
            cus: Vec::new(),
        })
    }

    fn sps(&self) -> &'a Sps {
        self.inp.sps
    }

    fn sh(&self) -> &'a SliceHeader {
        self.inp.sh
    }

    fn is_i(&self) -> bool {
        self.sh().sh_slice_type == SliceType::I
    }

    fn dec(&mut self) -> R<&mut ArithDecoder<'a>> {
        self.dec.as_mut().ok_or(Stop::Data)
    }

    fn bin(&mut self, ctx: usize) -> R<bool> {
        let dec = self.dec.as_mut().ok_or(Stop::Data)?;
        dec.decision(&mut self.ctx[ctx])
            .map(|b| b == 1)
            .ok_or(Stop::Data)
    }

    fn bypass(&mut self) -> R<bool> {
        self.dec()?.bypass().map(|b| b == 1).ok_or(Stop::Data)
    }

    fn bypass_bits(&mut self, n: u32) -> R<u32> {
        self.dec()?.bypass_bits(n).ok_or(Stop::Data)
    }

    /// TR binarization (9.3.3.3, cRiceParam 0) with the first bin context coded with `ctx`
    /// and the rest bypass coded (or all with `ctx` when `all_ctx`).
    fn tr(&mut self, c_max: u32, ctx: usize, all_ctx: bool) -> R<u32> {
        let mut v = 0;
        while v < c_max {
            let b = if v == 0 || all_ctx {
                self.bin(ctx)?
            } else {
                self.bypass()?
            };
            if !b {
                break;
            }
            v += 1;
        }
        Ok(v)
    }

    /// TB binarization (9.3.3.4), bypass coded.
    fn tb(&mut self, c_max: u32) -> R<u32> {
        let n = c_max + 1;
        let k = 31 - n.leading_zeros();
        let u = (1 << (k + 1)) - n;
        let mut v = self.bypass_bits(k)?;
        if v >= u {
            v = ((v << 1) | u32::from(self.bypass()?)) - u;
        }
        Ok(v)
    }

    /// Limited k-th order Exp-Golomb (9.3.3.6), bypass coded.
    fn limited_egk(&mut self, k: u32, max_pre_ext_len: u32, trunc_suffix_len: u32) -> R<u32> {
        let mut pre_ext_len = 0;
        while pre_ext_len < max_pre_ext_len && self.bypass()? {
            pre_ext_len += 1;
        }
        let escape_length = if pre_ext_len == max_pre_ext_len {
            trunc_suffix_len
        } else {
            pre_ext_len + k
        };
        let val = self.bypass_bits(escape_length)?;
        Ok(val + (((1u32 << pre_ext_len) - 1) << k))
    }

    // ---- neighbours (6.4.4) ----

    fn ctb_of(&self, x: u32, y: u32) -> u32 {
        (y >> self.d.ctb_log2) * self.tiles.pic_width_in_ctbs + (x >> self.d.ctb_log2)
    }

    fn tile_of(&self, ctb: u32) -> (usize, usize) {
        let w = self.tiles.pic_width_in_ctbs.max(1);
        (
            self.tiles.tile_col_of(ctb % w),
            self.tiles.tile_row_of(ctb / w),
        )
    }

    /// Whether CTB `ctb` is available to the current CTB: in the picture, the slice and the
    /// tile (6.4.4; earlier in decoding order for left and above neighbours).
    fn ctb_available(&self, ctb: Option<u32>) -> bool {
        ctb.is_some_and(|c| {
            self.in_slice.get(c as usize) == Some(&true)
                && self.tile_of(c) == self.tile_of(self.cur_ctb)
        })
    }

    /// The CU covering luma location (`xn`, `yn`) for channel type `ch`, `None` when not
    /// available (6.4.4), an error when available but not parsed.
    fn nb(&self, ch: usize, xn: i64, yn: i64) -> R<Option<Cell>> {
        if xn < 0 || yn < 0 || xn >= i64::from(self.d.pic_w) || yn >= i64::from(self.d.pic_h) {
            return Ok(None);
        }
        let (xn, yn) = (xn as u32, yn as u32);
        if !self.ctb_available(Some(self.ctb_of(xn, yn))) {
            return Ok(None);
        }
        let c = self.cells[ch][(yn as usize / 4) * self.w4 + xn as usize / 4];
        if c.known {
            Ok(Some(c))
        } else {
            Err(Stop::UnknownNeighbour)
        }
    }

    fn left_above(&self, ch: usize, x0: u32, y0: u32) -> R<(Option<Cell>, Option<Cell>)> {
        Ok((
            self.nb(ch, i64::from(x0) - 1, i64::from(y0))?,
            self.nb(ch, i64::from(x0), i64::from(y0) - 1)?,
        ))
    }

    fn store_cu(&mut self, cu: &ParsedCu, subblock_or_affine: bool) {
        self.fill(
            cu,
            Cell {
                known: true,
                w: cu.w as u16,
                h: cu.h as u16,
                cqt_depth: cu.cqt_depth,
                mode: Some(cu.mode),
                skip: cu.skip,
                subblock_or_affine,
            },
        );
    }

    /// Marks the area of `cu` as not parsed again.
    fn forget_cu(&mut self, cu: &ParsedCu) {
        self.fill(cu, Cell::default());
    }

    fn fill(&mut self, cu: &ParsedCu, cell: Cell) {
        let chs: &[usize] = match cu.tree {
            Tree::Single => &[0, 1],
            Tree::DualLuma => &[0],
            Tree::DualChroma => &[1],
        };
        for &ch in chs {
            for y in (cu.y / 4)..(cu.y + cu.h).div_ceil(4) {
                for x in (cu.x / 4)..(cu.x + cu.w).div_ceil(4) {
                    if let Some(c) = self.cells[ch].get_mut(y as usize * self.w4 + x as usize) {
                        *c = cell;
                    }
                }
            }
        }
    }

    // ---- coding_tree_unit() ----

    fn coding_tree_unit(&mut self, addr: u32) -> R<()> {
        let w = self.tiles.pic_width_in_ctbs;
        let (rx, ry) = (addr % w, addr / w);
        let ctb = 1u32 << self.d.ctb_log2;
        let (x0, y0) = (rx * ctb, ry * ctb);
        let sh = self.sh();
        if sh.sh_sao_luma_used_flag || sh.sh_sao_chroma_used_flag {
            self.sao(rx, ry)?;
        }
        self.alf_ctb(addr, rx, ry)?;
        if self.is_i() && self.sps().dual_tree.qtbtt_dual_tree_intra_flag {
            self.dual_tree_implicit_qt_split(x0, y0, ctb, 0)
        } else {
            self.coding_tree(Node {
                x0,
                y0,
                w: ctb,
                h: ctb,
                cqt_depth: 0,
                mtt_depth: 0,
                depth_offset: 0,
                part_idx: 0,
                split: Split::None,
                tree: Tree::Single,
                mode_type: ModeType::All,
            })
        }
    }

    /// `sao()` (7.3.11.3): everything bypass coded except the first bin of the merge flags
    /// and `sao_type_idx_*`; nothing of it feeds later contexts.
    fn sao(&mut self, rx: u32, ry: u32) -> R<()> {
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
            let mut abs = [0u32; 4];
            for a in &mut abs {
                let mut v = 0;
                while v < offset_cmax && self.bypass()? {
                    v += 1;
                }
                *a = v;
            }
            if type_idx[c] == 1 {
                for a in abs {
                    if a != 0 {
                        self.bypass()?;
                    }
                }
                self.bypass_bits(5)?;
            } else if c != 2 {
                self.bypass_bits(2)?;
            }
        }
        Ok(())
    }

    /// The ALF and CC-ALF syntax of `coding_tree_unit()` (7.3.11.2).
    fn alf_ctb(&mut self, addr: u32, rx: u32, ry: u32) -> R<()> {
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
                if !out.ctb_flag[c] {
                    continue;
                }
                if c == 0 {
                    let n = alf.aps_id_luma.len() as u32;
                    let use_aps = n > 0 && self.bin(ct::ALF_USE_APS_FLAG)?;
                    if use_aps {
                        if n > 1 {
                            self.tb(n - 1)?;
                        }
                    } else {
                        self.tb(15)?;
                    }
                } else {
                    let aps = self
                        .inp
                        .alf_aps
                        .get(&alf.aps_id_chroma)
                        .ok_or(Stop::UnknownParameter("ALF APS of sh_alf_aps_id_chroma"))?;
                    let alts = aps.alf_chroma_num_alt_filters_minus1;
                    if alts > 0 {
                        self.tr(alts, ct::ALF_CTB_FILTER_ALT_IDX + c - 1, true)?;
                    }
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
                out.cc_idc[i] = self.tr(filters, base + inc, false)? != 0;
            }
        }
        self.alf[addr as usize] = Some(out);
        Ok(())
    }

    /// `dual_tree_implicit_qt_split()` (7.3.11.3).
    fn dual_tree_implicit_qt_split(&mut self, x0: u32, y0: u32, size: u32, cqt: u8) -> R<()> {
        if size > 64 {
            let half = size / 2;
            let (x1, y1) = (x0 + half, y0 + half);
            self.dual_tree_implicit_qt_split(x0, y0, half, cqt + 1)?;
            if x1 < self.d.pic_w {
                self.dual_tree_implicit_qt_split(x1, y0, half, cqt + 1)?;
            }
            if y1 < self.d.pic_h {
                self.dual_tree_implicit_qt_split(x0, y1, half, cqt + 1)?;
            }
            if x1 < self.d.pic_w && y1 < self.d.pic_h {
                self.dual_tree_implicit_qt_split(x1, y1, half, cqt + 1)?;
            }
            return Ok(());
        }
        for tree in [Tree::DualLuma, Tree::DualChroma] {
            self.coding_tree(Node {
                x0,
                y0,
                w: size,
                h: size,
                cqt_depth: cqt,
                mtt_depth: 0,
                depth_offset: 0,
                part_idx: 0,
                split: Split::None,
                tree,
                mode_type: ModeType::All,
            })?;
        }
        Ok(())
    }

    /// allowSplitQt/Bt/Tt (6.4.1-6.4.3).
    fn allowed_splits(&self, n: &Node) -> AllowedSplits {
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
    fn split_mode(&mut self, n: &Node, a: &AllowedSplits) -> R<Split> {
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
        Ok(match (vertical, binary) {
            (false, false) => Split::TtHor,
            (false, true) => Split::BtHor,
            (true, false) => Split::TtVer,
            (true, true) => Split::BtVer,
        })
    }

    /// `modeTypeCondition` (7.4.11.4).
    fn mode_type_condition(&self, n: &Node, split: Split) -> u8 {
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

    /// `coding_tree()` (7.3.11.4).
    fn coding_tree(&mut self, n: Node) -> R<()> {
        let a = self.allowed_splits(&n);
        let split = self.split_mode(&n, &a)?;
        if split == Split::None {
            return self.coding_unit(&n);
        }
        let mode_type = match self.mode_type_condition(&n, split) {
            1 => ModeType::Intra,
            2 => {
                let ch = usize::from(n.tree == Tree::DualChroma);
                let (l, t) = self.left_above(ch, n.x0, n.y0)?;
                let intra = |c: Option<Cell>| c.is_some_and(|c| c.mode == Some(CuMode::Intra));
                let inc = usize::from(intra(l) || intra(t));
                if self.bin(ct::NON_INTER_FLAG + inc)? {
                    ModeType::Intra
                } else {
                    ModeType::Inter
                }
            }
            _ => n.mode_type,
        };
        let tree = if mode_type == ModeType::Intra {
            Tree::DualLuma
        } else {
            n.tree
        };
        let child = |x0, y0, w, h, cqt: u8, mtt: u8, depth_offset: u8, part_idx: u8| Node {
            x0,
            y0,
            w,
            h,
            cqt_depth: cqt,
            mtt_depth: mtt,
            depth_offset,
            part_idx,
            split,
            tree,
            mode_type,
        };
        let (pw, ph) = (self.d.pic_w, self.d.pic_h);
        let (c, m) = (n.cqt_depth, n.mtt_depth + 1);
        match split {
            Split::Qt => {
                let (x1, y1) = (n.x0 + n.w / 2, n.y0 + n.h / 2);
                let (w, h) = (n.w / 2, n.h / 2);
                self.coding_tree(child(n.x0, n.y0, w, h, c + 1, 0, 0, 0))?;
                if x1 < pw {
                    self.coding_tree(child(x1, n.y0, w, h, c + 1, 0, 0, 1))?;
                }
                if y1 < ph {
                    self.coding_tree(child(n.x0, y1, w, h, c + 1, 0, 0, 2))?;
                }
                if x1 < pw && y1 < ph {
                    self.coding_tree(child(x1, y1, w, h, c + 1, 0, 0, 3))?;
                }
            }
            Split::BtVer => {
                let off = n.depth_offset + u8::from(n.x0 + n.w > pw);
                let x1 = n.x0 + n.w / 2;
                self.coding_tree(child(n.x0, n.y0, n.w / 2, n.h, c, m, off, 0))?;
                if x1 < pw {
                    self.coding_tree(child(x1, n.y0, n.w / 2, n.h, c, m, off, 1))?;
                }
            }
            Split::BtHor => {
                let off = n.depth_offset + u8::from(n.y0 + n.h > ph);
                let y1 = n.y0 + n.h / 2;
                self.coding_tree(child(n.x0, n.y0, n.w, n.h / 2, c, m, off, 0))?;
                if y1 < ph {
                    self.coding_tree(child(n.x0, y1, n.w, n.h / 2, c, m, off, 1))?;
                }
            }
            Split::TtVer => {
                let q = n.w / 4;
                let off = n.depth_offset;
                self.coding_tree(child(n.x0, n.y0, q, n.h, c, m, off, 0))?;
                self.coding_tree(child(n.x0 + q, n.y0, 2 * q, n.h, c, m, off, 1))?;
                self.coding_tree(child(n.x0 + 3 * q, n.y0, q, n.h, c, m, off, 2))?;
            }
            Split::TtHor => {
                let q = n.h / 4;
                let off = n.depth_offset;
                self.coding_tree(child(n.x0, n.y0, n.w, q, c, m, off, 0))?;
                self.coding_tree(child(n.x0, n.y0 + q, n.w, 2 * q, c, m, off, 1))?;
                self.coding_tree(child(n.x0, n.y0 + 3 * q, n.w, q, c, m, off, 2))?;
            }
            Split::None => unreachable!(),
        }
        if n.mode_type == ModeType::All && mode_type == ModeType::Intra {
            self.coding_tree(Node {
                depth_offset: 0,
                part_idx: 0,
                tree: Tree::DualChroma,
                mode_type,
                ..n
            })?;
        }
        Ok(())
    }

    /// The prediction mode of a coding unit (7.3.11.5): `cu_skip_flag`, `pred_mode_flag`,
    /// `pred_mode_ibc_flag` and `pred_mode_plt_flag`, read or inferred (7.4.12.2); returns
    /// `cu_skip_flag` and the mode.
    fn cu_pred_mode(&mut self, n: &Node, is_i: bool, mode_type: ModeType) -> R<(bool, CuMode)> {
        let (w, h) = (n.w, n.h);
        let sps = self.sps();
        let ch = usize::from(n.tree == Tree::DualChroma);
        let is_4x4 = w == 4 && h == 4;
        let le64 = w <= 64 && h <= 64;
        let mut skip = false;
        let mut mode = CuMode::Intra;
        if !is_i || sps.sps_ibc_enabled_flag {
            if n.tree != Tree::DualChroma
                && ((!is_4x4 && mode_type != ModeType::Intra) || (sps.sps_ibc_enabled_flag && le64))
            {
                let (l, t) = self.left_above(0, n.x0, n.y0)?;
                let inc =
                    usize::from(l.is_some_and(|c| c.skip)) + usize::from(t.is_some_and(|c| c.skip));
                skip = self.bin(ct::CU_SKIP_FLAG + inc)?;
            }
            let intra = if !skip && !is_i && !is_4x4 && mode_type == ModeType::All {
                let (l, t) = self.left_above(ch, n.x0, n.y0)?;
                let f = |c: Option<Cell>| c.is_some_and(|c| c.mode == Some(CuMode::Intra));
                self.bin(ct::PRED_MODE_FLAG + usize::from(f(l) || f(t)))?
            } else {
                is_4x4 || mode_type == ModeType::Intra || (mode_type != ModeType::Inter && is_i)
            };
            mode = if intra { CuMode::Intra } else { CuMode::Inter };
            let read_ibc = ((is_i && !skip)
                || (!is_i && (mode != CuMode::Intra || (is_4x4 && !skip))))
                && le64
                && mode_type != ModeType::Inter
                && sps.sps_ibc_enabled_flag
                && n.tree != Tree::DualChroma;
            let ibc = if read_ibc {
                let (l, t) = self.left_above(ch, n.x0, n.y0)?;
                let f =
                    |c: Option<Cell>| usize::from(c.is_some_and(|c| c.mode == Some(CuMode::Ibc)));
                self.bin(ct::PRED_MODE_IBC_FLAG + f(l) + f(t))?
            } else if skip && (is_4x4 || mode_type == ModeType::Intra) {
                true
            } else if !le64 || mode_type == ModeType::Inter || n.tree == Tree::DualChroma {
                false
            } else {
                is_i && sps.sps_ibc_enabled_flag
            };
            if ibc {
                mode = CuMode::Ibc;
            }
        }
        if mode == CuMode::Intra
            && sps.sps_palette_enabled_flag
            && le64
            && !skip
            && mode_type != ModeType::Inter
            && w * h
                > if n.tree != Tree::DualChroma {
                    16
                } else {
                    16 * self.d.sub_wc * self.d.sub_hc
                }
            && (mode_type != ModeType::Intra || n.tree != Tree::DualChroma)
            && self.bin(ct::PRED_MODE_PLT_FLAG)?
        {
            mode = CuMode::Palette;
        }
        Ok((skip, mode))
    }

    /// `coding_unit()` (7.3.11.5) up to the syntax this parser implements.
    fn coding_unit(&mut self, n: &Node) -> R<()> {
        let (w, h) = (n.w, n.h);
        let is_i = self.is_i();
        let mut mode_type = n.mode_type;
        if is_i && (w > 64 || h > 64) {
            mode_type = ModeType::Intra;
        }
        let (skip, mode) = self.cu_pred_mode(n, is_i, mode_type)?;
        let mut cu = ParsedCu {
            x: n.x0,
            y: n.y0,
            w,
            h,
            tree: n.tree,
            cqt_depth: n.cqt_depth,
            mtt_depth: n.mtt_depth,
            split: n.split,
            mode,
            skip,
            merge: skip,
            mvd: [None, None],
        };
        match mode {
            CuMode::Intra | CuMode::Palette => {
                self.store_cu(&cu, false);
                self.cus.push(cu);
                return Err(Stop::Unsupported(if mode == CuMode::Intra {
                    "intra prediction syntax"
                } else {
                    "palette coding"
                }));
            }
            CuMode::Inter | CuMode::Ibc if n.tree == Tree::DualChroma => {
                // Not reachable for conforming streams: chroma trees are intra.
                return Err(Stop::Unsupported("inter CU in a chroma tree"));
            }
            _ => {}
        }
        if !skip {
            cu.merge = self.bin(ct::GENERAL_MERGE_FLAG)?;
        }
        let r = if cu.merge {
            self.merge_data(&mut cu)
        } else if mode == CuMode::Ibc {
            self.ibc_amvp(&mut cu)
        } else {
            self.amvp(&mut cu)
        };
        let subblock_or_affine = match r {
            Ok(s) => s,
            Err(e) => {
                // The mode and merge flag were read; motion data read only in part is not
                // reported.
                cu.mvd = [None, None];
                self.cus.push(cu);
                return Err(e);
            }
        };
        let coded = if !cu.merge {
            match self.bin(ct::CU_CODED_FLAG) {
                Ok(c) => c,
                Err(e) => {
                    self.cus.push(cu);
                    return Err(e);
                }
            }
        } else {
            !skip
        };
        self.store_cu(&cu, subblock_or_affine);
        self.cus.push(cu);
        if coded {
            return Err(Stop::Unsupported("transform_tree() / residual coding"));
        }
        Ok(())
    }

    /// `merge_data()` (7.3.11.7); returns `merge_subblock_flag`.
    fn merge_data(&mut self, cu: &mut ParsedCu) -> R<bool> {
        let (w, h) = (cu.w, cu.h);
        let d = &self.d;
        if cu.mode == CuMode::Ibc {
            if d.max_num_ibc_merge_cand > 1 {
                self.tr(d.max_num_ibc_merge_cand - 1, ct::MERGE_IDX, false)?;
            }
            return Ok(false);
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
        }
        if subblock {
            if max_sub > 1 {
                self.tr(max_sub - 1, ct::MERGE_SUBBLOCK_IDX, false)?;
            }
            return Ok(true);
        }
        let sps = self.sps();
        let is_b = self.sh().sh_slice_type == SliceType::B;
        let ciip_ok = sps.sps_ciip_enabled_flag && !cu.skip && w * h >= 64;
        let gpm_ok = sps.sps_gpm_enabled_flag && is_b && w >= 8 && h >= 8 && w < 8 * h && h < 8 * w;
        let regular = if w < 128 && h < 128 && (ciip_ok || gpm_ok) {
            self.bin(ct::REGULAR_MERGE_FLAG + usize::from(!cu.skip))?
        } else {
            true
        };
        if regular {
            let mmvd = sps.sps_mmvd_enabled_flag && self.bin(ct::MMVD_MERGE_FLAG)?;
            if mmvd {
                if max_merge > 1 {
                    self.bin(ct::MMVD_CAND_FLAG)?;
                }
                self.tr(7, ct::MMVD_DISTANCE_IDX, false)?;
                self.bypass_bits(2)?;
            } else if max_merge > 1 {
                self.tr(max_merge - 1, ct::MERGE_IDX, false)?;
            }
        } else {
            let ciip = if ciip_ok && gpm_ok && w < 128 && h < 128 {
                self.bin(ct::CIIP_FLAG)?
            } else {
                ciip_ok
            };
            if ciip {
                if max_merge > 1 {
                    self.tr(max_merge - 1, ct::MERGE_IDX, false)?;
                }
            } else {
                self.bypass_bits(6)?;
                self.tr(max_gpm.saturating_sub(1), ct::MERGE_IDX, false)?;
                if max_gpm > 2 {
                    self.tr(max_gpm - 2, ct::MERGE_IDX, false)?;
                }
            }
        }
        Ok(false)
    }

    /// ctxInc of `merge_subblock_flag` and `inter_affine_flag` (9.3.4.2.2).
    fn affine_inc(&self, x0: u32, y0: u32) -> R<usize> {
        let (l, t) = self.left_above(0, x0, y0)?;
        Ok(usize::from(l.is_some_and(|c| c.subblock_or_affine))
            + usize::from(t.is_some_and(|c| c.subblock_or_affine)))
    }

    /// `mvd_coding()` (7.3.11.8).
    fn mvd_coding(&mut self) -> R<(i32, i32)> {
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
        Ok((out[0], out[1]))
    }

    /// The IBC AMVP branch of `coding_unit()`.
    fn ibc_amvp(&mut self, cu: &mut ParsedCu) -> R<bool> {
        let mvd = self.mvd_coding()?;
        if self.d.max_num_ibc_merge_cand > 1 {
            self.bin(ct::MVP_FLAG)?;
        }
        let mut shift = 4;
        if self.sps().sps_amvr_enabled_flag && mvd != (0, 0) {
            // amvr_precision_idx, cMax 1, ctxInc 1.
            shift = 4 + 2 * self.tr(1, ct::AMVR_PRECISION_IDX + 1, true)?;
        }
        cu.mvd[0] = Some((mvd.0 << shift, mvd.1 << shift));
        Ok(false)
    }

    /// The inter AMVP branch of `coding_unit()`; returns `inter_affine_flag`.
    fn amvp(&mut self, cu: &mut ParsedCu) -> R<bool> {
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
        }
        let mut affine = false;
        let mut affine_type = false;
        if sps.sps_affine_enabled_flag && w >= 16 && h >= 16 {
            let inc = self.affine_inc(cu.x, cu.y)?;
            affine = self.bin(ct::INTER_AFFINE_FLAG + inc)?;
            if sps.sps_6param_affine_enabled_flag && affine {
                affine_type = self.bin(ct::CU_AFFINE_TYPE_FLAG)?;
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
            self.bin(ct::MVP_FLAG)?;
        }
        let mut shift = 2;
        let amvr = if affine {
            sps.sps_affine_amvr_enabled_flag
        } else {
            sps.sps_amvr_enabled_flag
        };
        if amvr && nonzero && self.bin(ct::AMVR_FLAG + usize::from(affine))? {
            shift = if affine {
                4 * self.tr(1, ct::AMVR_PRECISION_IDX + 2, true)? // 0: 1/16, 1: 1
            } else {
                // amvr_precision_idx cMax 2: bins with ctxInc 0 and 1.
                let mut idx = 0;
                if self.bin(ct::AMVR_PRECISION_IDX)? {
                    idx = 1;
                    if self.bin(ct::AMVR_PRECISION_IDX + 1)? {
                        idx = 2;
                    }
                }
                [3, 4, 6][idx]
            };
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
                self.tr(if nb { 4 } else { 2 }, ct::BCW_IDX, false)?;
            }
        }
        for lx in 0..2 {
            let used = if lx == 0 { pred != 1 } else { pred != 0 };
            if used {
                let m = mvd[lx][0];
                cu.mvd[lx] = Some((m.0 << shift, m.1 << shift));
            }
        }
        Ok(affine)
    }

    /// `ref_idx_lX`: TR with cMax `c_max`, the first two bins context coded (ctxInc 0, 1).
    fn ref_idx(&mut self, c_max: u32) -> R<u32> {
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

/// A `coding_tree()` node.
#[derive(Debug, Clone, Copy)]
struct Node {
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    cqt_depth: u8,
    mtt_depth: u8,
    depth_offset: u8,
    part_idx: u8,
    /// The split that produced this node.
    split: Split,
    tree: Tree,
    mode_type: ModeType,
}

/// The CTUs of a slice in a picture larger than the parser handles: none parsed.
fn unparsed_picture(addrs: &[u32]) -> Vec<ParsedCtu> {
    let stop = Some(Stop::UnknownParameter(
        "picture larger than MaxLumaPs of the highest level",
    ));
    addrs
        .iter()
        .enumerate()
        .map(|(k, &addr)| ParsedCtu {
            addr,
            cus: Vec::new(),
            complete: false,
            stop: if k == 0 { stop } else { None },
        })
        .collect()
}

/// Starts the arithmetic decoder of a substream at RBSP offset `sub_start` with the contexts
/// `ctx`, or, for the first CTB of a WPP row (`wpp_row` = its address, row and the picture
/// width in CTBs), with those stored after the CTU above when that is available (9.3.1).
/// Returns why the substream cannot be parsed, if it cannot.
fn start_substream<'a>(
    p: &mut Parser<'a>,
    rbsp: &'a [u8],
    sub_start: Option<usize>,
    ctx: Vec<Context>,
    wpp_row: Option<(u32, u32, u32)>,
    wpp_store: &HashMap<u32, Vec<Context>>,
) -> Option<Stop> {
    p.dec = sub_start
        .and_then(|s| rbsp.get(s..))
        .and_then(ArithDecoder::new);
    p.ctx = ctx;
    let mut start_stop = match (sub_start, &p.dec) {
        (None, _) => Some(Stop::NoStart),
        (Some(_), None) => Some(Stop::Data),
        _ => None,
    };
    if let Some((addr, ry, width)) = wpp_row {
        let above = (ry > 0).then(|| addr - width);
        if p.ctb_available(above) {
            match wpp_store.get(&(ry - 1)) {
                Some(c) => p.ctx = c.clone(),
                None => start_stop = start_stop.or(Some(Stop::UnknownNeighbour)),
            }
        }
    }
    start_stop
}

/// The CTU at `addr`, parsed when its substream's decoder is `alive` (which a stop ends);
/// `stop` is why its substream could not start, for the first CTU of one.
fn parse_ctu(p: &mut Parser, addr: u32, stop: Option<Stop>, alive: &mut bool) -> ParsedCtu {
    let mut ctu = ParsedCtu {
        addr,
        cus: Vec::new(),
        complete: false,
        stop,
    };
    if *alive {
        p.cus.clear();
        let r = p.coding_tree_unit(addr);
        ctu.cus = std::mem::take(&mut p.cus);
        match r {
            Ok(()) => ctu.complete = true,
            Err(stop) => {
                abseil::vlog!(2, "VVC CTU {}: parse stopped: {:?}", addr, stop);
                ctu.stop = Some(stop);
                *alive = false;
            }
        }
    }
    ctu
}

/// A substream that does not end with its terminating 1 bit lost sync with the data: its
/// CTUs lose their CUs (and what was derived from them) and are marked [`Stop::Desync`].
fn discard_substream(
    p: &mut Parser,
    ctus: &mut [ParsedCtu],
    wpp_store: &mut HashMap<u32, Vec<Context>>,
    width: u32,
) {
    for c in ctus {
        for cu in std::mem::take(&mut c.cus) {
            p.forget_cu(&cu);
        }
        c.complete = false;
        c.stop = Some(Stop::Desync);
        p.alf[c.addr as usize] = None;
        wpp_store.remove(&(c.addr / width));
    }
}

/// After the terminating bin equal to 1 of a substream starting at RBSP byte `start`, with
/// `end_bits` its bits the decoder read: the last of them must be the 1 the encoder's flush
/// writes last (9.3.5.6: `alignment_bit_equal_to_one` of `byte_alignment()`, or the
/// `rbsp_stop_one_bit` at the end of the slice) and the bits after it to the byte boundary 0.
/// Returns the RBSP byte after them.
fn substream_end(rbsp: &[u8], start: usize, end_bits: usize) -> Option<usize> {
    let data = rbsp.get(start..)?;
    let bit = |i: usize| data.get(i / 8).map(|b| (b >> (7 - i % 8)) & 1);
    if bit(end_bits.checked_sub(1)?)? != 1 {
        return None;
    }
    let end = end_bits.div_ceil(8);
    (end_bits..end * 8)
        .all(|i| bit(i) == Some(0))
        .then_some(start + end)
}

/// Parse `slice_data()` of one slice: `rbsp` is the slice NAL unit's RBSP and `starts` the RBSP
/// offsets of its substreams (`slice_data()` and each entry point). Every CTB of the slice
/// gets a [`ParsedCtu`], in decoding order.
pub(crate) fn parse_slice_data(inp: &SliceInput, rbsp: &[u8], starts: &[usize]) -> Vec<ParsedCtu> {
    let sps = inp.sps;
    let sh = inp.sh;
    let addrs = sh.ctb_addrs();
    let Some(mut p) = Parser::new(inp, &addrs) else {
        return unparsed_picture(&addrs);
    };
    let pic_ctbs = p.in_slice.len();
    let init_type = ct::init_type(sh.sh_slice_type, sh.sh_cabac_init_flag);
    let qp = sh.slice_qp_y;
    let wpp = sps.sps_entropy_coding_sync_enabled_flag;
    let width = p.tiles.pic_width_in_ctbs.max(1);
    let mut out: Vec<ParsedCtu> = Vec::with_capacity(addrs.len());
    let mut substream = 0usize;
    // The first CTU of the current substream in `out`, its RBSP start, and whether its
    // decoder is still running.
    let mut sub_first = 0usize;
    let mut sub_start: Option<usize> = None;
    let mut alive = false;
    // Why a substream could not start, for its first CTU.
    let mut first_stop: Option<Stop> = None;
    // The context variables stored after the first CTB of each CTB row of a tile (9.3.2.4).
    let mut wpp_store: HashMap<u32, Vec<Context>> = HashMap::new();
    // RBSP end (bytes) of the previous substream when it was parsed to its terminating bit.
    let mut prev_end: Option<usize> = None;
    for (k, &addr) in addrs.iter().enumerate() {
        if addr as usize >= pic_ctbs {
            break;
        }
        p.cur_ctb = addr;
        let (rx, ry) = (addr % width, addr / width);
        let tile = p.tile_of(addr);
        let first_in_tile_row = rx == p.tiles.col_bd[tile.0];
        let new_substream = k == 0
            || p.tile_of(addrs[k - 1]) != tile
            || (wpp && first_in_tile_row && addrs[k - 1] / width != ry);
        if new_substream {
            if k > 0 {
                substream += 1;
            }
            sub_first = out.len();
            sub_start = if substream == 0 {
                starts.first().copied()
            } else if starts.len() > 1 {
                starts.get(substream).copied()
            } else {
                // No entry points: the substream follows the previous one's byte_alignment().
                prev_end
            };
            let wpp_row = (wpp && first_in_tile_row).then_some((addr, ry, width));
            let start_stop = start_substream(
                &mut p,
                rbsp,
                sub_start,
                ctx_init(init_type, qp),
                wpp_row,
                &wpp_store,
            );
            alive = start_stop.is_none();
            first_stop = start_stop;
            prev_end = None;
        }
        let ctu = parse_ctu(&mut p, addr, first_stop.take(), &mut alive);
        if ctu.complete && wpp && first_in_tile_row {
            wpp_store.insert(ry, p.ctx.clone());
        }
        out.push(ctu);
        // End of a substream: end_of_slice_one_bit, end_of_tile_one_bit or
        // end_of_subset_one_bit (7.3.11.1), each equal to 1.
        let ends_substream = k + 1 == addrs.len() || {
            let next = addrs[k + 1];
            p.tile_of(next) != tile || (wpp && next / width != ry)
        };
        if alive && ends_substream {
            let dec = p.dec.as_mut().expect("alive implies a decoder");
            let end = match (dec.terminate(), sub_start) {
                (Some(1), Some(s)) => substream_end(rbsp, s, dec.end_bits()),
                _ => None,
            };
            // Where the next substream must start: its entry point, or (the last substream of
            // the slice) the rbsp_slice_trailing_bits() already read, followed only by
            // cabac_zero_words (0x0000 each) of rbsp_slice_trailing_bits().
            let in_place = end.is_some_and(|e| {
                if k + 1 == addrs.len() {
                    (starts.len() == 1 || starts.len() == substream + 1)
                        && rbsp.get(e..).is_some_and(|r| r.iter().all(|&b| b == 0))
                } else {
                    starts.len() == 1 || starts.get(substream + 1) == Some(&e)
                }
            });
            if in_place {
                prev_end = end;
            } else {
                // The parse lost sync with the data somewhere in this substream: none of it
                // can be trusted, nor anything derived from it.
                abseil::vlog!(
                    1,
                    "VVC slice: substream {} does not end with its terminating bit where its data ends",
                    substream
                );
                discard_substream(&mut p, &mut out[sub_first..], &mut wpp_store, width);
            }
        }
        if ends_substream {
            alive = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cabac::encoder::ArithEncoder;
    use crate::pps::CtbRect;
    use crate::slice::{AlfParams, PhPartition};
    use crate::sps::AlfConfig;
    use proptest::prelude::*;

    /// A 64x64 picture of four 32x32 CTUs in one P slice: SAO luma and ALF luma on, no
    /// QT/MTT split allowed in inter slices (MinQtSizeY 32, MaxMttDepth 0), six merge
    /// candidates, every other inter tool off.
    fn p_slice() -> (Sps, Pps, PictureHeader, SliceHeader) {
        let sps = Sps {
            sps_log2_ctu_size_minus5: 0,
            sps_log2_min_luma_coding_block_size_minus2: 0,
            sps_sao_enabled_flag: true,
            alf: AlfConfig {
                alf_enabled_flag: true,
                ccalf_enabled_flag: false,
            },
            ..Sps::default()
        };
        let pps = Pps {
            pps_pic_width_in_luma_samples: 64,
            pps_pic_height_in_luma_samples: 64,
            ..Pps::default()
        };
        let ph = PictureHeader {
            partition: PhPartition {
                log2_diff_min_qt_min_cb_inter_slice: 3,
                max_mtt_hierarchy_depth_inter_slice: 0,
                ..PhPartition::default()
            },
            ..PictureHeader::default()
        };
        let sh = SliceHeader {
            sh_slice_type: SliceType::P,
            slice_qp_y: 32,
            num_ref_idx_active: [1, 0],
            sh_sao_luma_used_flag: true,
            alf: AlfParams {
                enabled_flag: true,
                aps_id_luma: vec![0],
                ..AlfParams::default()
            },
            pic_width_in_ctbs: 2,
            ctb_rects: vec![CtbRect {
                x0: 0,
                x1: 2,
                y0: 0,
                y1: 2,
            }],
            ..SliceHeader::default()
        };
        (sps, pps, ph, sh)
    }

    /// Test-side bin writer: the context of each bin is given as table offset + ctxInc
    /// worked out by hand from 9.3.4.2, not by the parser.
    struct Bins {
        e: ArithEncoder,
        ctx: Vec<Context>,
    }

    impl Bins {
        fn new(sh: &SliceHeader) -> Self {
            Self {
                e: ArithEncoder::new(),
                ctx: ctx_init(
                    ct::init_type(sh.sh_slice_type, sh.sh_cabac_init_flag),
                    sh.slice_qp_y,
                ),
            }
        }
        fn ctx(&mut self, i: usize, bin: u32) -> &mut Self {
            self.e.decision(&mut self.ctx[i], bin);
            self
        }
        fn byp(&mut self, bins: &[u32]) -> &mut Self {
            for &b in bins {
                self.e.bypass(b);
            }
            self
        }
        /// The bytes and the number of bits the flush ends at.
        fn end_with_bits(mut self) -> (Vec<u8>, usize) {
            self.e.terminate(1);
            (self.e.bytes(), self.e.bits.len())
        }
    }

    /// The four CTUs of [`p_slice`], every ctxInc by hand:
    /// - CTU 0 (no neighbours): sao_type_idx_luma 0; alf_ctb_flag ctxInc 0 = 1,
    ///   alf_use_aps_flag 1; cu_skip_flag ctxInc 0 = 1, merge_idx 0.
    /// - CTU 1 (left CTU 0): sao_merge_left_flag 0, sao_type_idx_luma 2 (edge), offsets
    ///   1 0 2 0 (TR cMax 31), eo class 3; alf_ctb_flag ctxInc 1 = 1, alf_use_aps_flag 0,
    ///   alf_luma_fixed_filter_idx 15 (TB cMax 15: 4 bits); cu_skip_flag ctxInc 1 = 1,
    ///   merge_idx 2.
    /// - CTU 2 (above CTU 0): sao_merge_up_flag 1; alf_ctb_flag ctxInc 1 = 1,
    ///   alf_use_aps_flag 1; cu_skip_flag ctxInc 1 = 0, pred_mode_flag ctxInc 0 = 0,
    ///   general_merge_flag 0, MVD (3, -1) quarter samples, mvp_l0_flag 1, cu_coded_flag 0.
    /// - CTU 3 (left CTU 2, above CTU 1): sao_merge_left/up 0 0, sao_type_idx_luma 0;
    ///   alf_ctb_flag ctxInc 2 = 0; cu_skip_flag ctxInc 1 (left not skipped, above
    ///   skipped) = 1, merge_idx 0. Then end_of_slice_one_bit.
    fn p_slice_data(sh: &SliceHeader) -> Vec<u8> {
        p_slice_data_bits(sh).0
    }

    /// [`p_slice_data`] and the number of bits its flush ends at.
    fn p_slice_data_bits(sh: &SliceHeader) -> (Vec<u8>, usize) {
        let mut b = Bins::new(sh);
        // CTU 0
        b.ctx(ct::SAO_TYPE_IDX, 0);
        b.ctx(ct::ALF_CTB_FLAG, 1).ctx(ct::ALF_USE_APS_FLAG, 1);
        b.ctx(ct::CU_SKIP_FLAG, 1).ctx(ct::MERGE_IDX, 0);
        // CTU 1
        b.ctx(ct::SAO_MERGE_FLAG, 0)
            .ctx(ct::SAO_TYPE_IDX, 1)
            .byp(&[1])
            .byp(&[1, 0, 0, 1, 1, 0, 0])
            .byp(&[1, 1]);
        b.ctx(ct::ALF_CTB_FLAG + 1, 1)
            .ctx(ct::ALF_USE_APS_FLAG, 0)
            .byp(&[1, 1, 1, 1]);
        b.ctx(ct::CU_SKIP_FLAG + 1, 1)
            .ctx(ct::MERGE_IDX, 1)
            .byp(&[1, 0]);
        // CTU 2
        b.ctx(ct::SAO_MERGE_FLAG, 1);
        b.ctx(ct::ALF_CTB_FLAG + 1, 1).ctx(ct::ALF_USE_APS_FLAG, 1);
        b.ctx(ct::CU_SKIP_FLAG + 1, 0)
            .ctx(ct::PRED_MODE_FLAG, 0)
            .ctx(ct::GENERAL_MERGE_FLAG, 0);
        // mvd_coding: greater0 x y, greater1 x y, abs_mvd_minus2 x (EG1 of 1: 0 1), sign
        // x, sign y.
        b.ctx(ct::ABS_MVD_GREATER0_FLAG, 1)
            .ctx(ct::ABS_MVD_GREATER0_FLAG, 1)
            .ctx(ct::ABS_MVD_GREATER1_FLAG, 1)
            .ctx(ct::ABS_MVD_GREATER1_FLAG, 0)
            .byp(&[0, 1, 0, 1]);
        b.ctx(ct::MVP_FLAG, 1).ctx(ct::CU_CODED_FLAG, 0);
        // CTU 3
        b.ctx(ct::SAO_MERGE_FLAG, 0)
            .ctx(ct::SAO_MERGE_FLAG, 0)
            .ctx(ct::SAO_TYPE_IDX, 0);
        b.ctx(ct::ALF_CTB_FLAG + 2, 0);
        b.ctx(ct::CU_SKIP_FLAG + 1, 1).ctx(ct::MERGE_IDX, 0);
        b.end_with_bits()
    }

    fn parse(
        sps: &Sps,
        pps: &Pps,
        ph: &PictureHeader,
        sh: &SliceHeader,
        data: &[u8],
        starts: &[usize],
    ) -> Vec<ParsedCtu> {
        let aps = HashMap::new();
        let inp = SliceInput {
            sps,
            pps,
            ph,
            sh,
            alf_aps: &aps,
        };
        parse_slice_data(&inp, data, starts)
    }

    fn cu(x: u32, y: u32, skip: bool, merge: bool, mvd: Option<(i32, i32)>) -> ParsedCu {
        ParsedCu {
            x,
            y,
            w: 32,
            h: 32,
            tree: Tree::Single,
            cqt_depth: 0,
            mtt_depth: 0,
            split: Split::None,
            mode: CuMode::Inter,
            skip,
            merge,
            mvd: [mvd, None],
        }
    }

    #[test]
    fn hand_coded_p_slice() {
        let (sps, pps, ph, sh) = p_slice();
        let data = p_slice_data(&sh);
        let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
        let want = [
            cu(0, 0, true, true, None),
            cu(32, 0, true, true, None),
            // AmvrShift 2: quarter samples to 1/16.
            cu(0, 32, false, false, Some((12, -4))),
            cu(32, 32, true, true, None),
        ];
        assert_eq!(got.len(), 4);
        for (k, c) in got.iter().enumerate() {
            assert_eq!(
                (c.addr, c.complete, c.stop, &c.cus[..]),
                (k as u32, true, None, std::slice::from_ref(&want[k])),
                "CTU {k}"
            );
        }
    }

    /// A substream whose bins were read but that does not end with its terminating 1 bit
    /// (here: the bin string of the slice with CTU 3's skip flag flipped to 0, which reads
    /// on into the zero padding) is dropped as a whole, with the reason on every CTU.
    #[test]
    fn substream_without_terminating_bit_is_dropped() {
        let (sps, pps, ph, sh) = p_slice();
        let mut data = p_slice_data(&sh);
        // Garbage after the flush keeps the decoder going; flipping the last byte keeps
        // CTUs 0-2 bit-exact up to the point their bins end.
        let last = data.len() - 1;
        data[last] ^= 0xff;
        data.extend([0u8; 4]);
        let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
        if got.iter().all(|c| c.complete) {
            // The flip happened to leave the bins and the terminating bit intact.
            return;
        }
        for c in &got {
            assert!(!c.complete && c.cus.is_empty(), "{c:?}");
        }
        assert!(got
            .iter()
            .any(|c| matches!(c.stop, Some(Stop::Desync) | Some(Stop::Data))));
    }

    /// The data of a substream must end right after its terminating bit: the flush's last bit 1,
    /// zero bits to the byte boundary, then (at the end of the slice) only cabac_zero_words.
    #[test]
    fn substream_must_end_where_its_data_ends() {
        let (sps, pps, ph, sh) = p_slice();
        let dropped = |data: &[u8], starts: &[usize]| {
            let got = parse(&sps, &pps, &ph, &sh, data, starts);
            got.iter()
                .all(|c| !c.complete && c.cus.is_empty() && c.stop == Some(Stop::Desync))
        };
        let (data, bits) = p_slice_data_bits(&sh);
        assert!(!dropped(&data, &[0]));
        // cabac_zero_words after the trailing bits.
        let mut zeros = data.clone();
        zeros.extend([0, 0, 0, 0]);
        assert!(parse(&sps, &pps, &ph, &sh, &zeros, &[0])
            .iter()
            .all(|c| c.complete));
        // Anything else after them.
        let mut more = data.clone();
        more.push(0x80);
        assert!(dropped(&more, &[0]));
        // A 1 among the alignment bits after the flush's last bit.
        assert_ne!(bits % 8, 0, "the hand-coded slice has alignment bits");
        {
            let mut one = data.clone();
            one[bits / 8] |= 0x80 >> (bits % 8);
            assert!(dropped(&one, &[0]));
        }
        // An entry point that does not follow the substream (here one past its end) and an
        // entry point after the last substream: the data does not end where it should.
        assert!(dropped(&data, &[0, data.len()]));
    }

    /// The parse of any prefix of the slice data reports, per CTU, a prefix of the CUs of
    /// the full parse (the last one's MVDs possibly missing), and complete CTUs only where
    /// the full parse has them.
    fn check_prefix(full: &[ParsedCtu], part: &[ParsedCtu]) {
        assert_eq!(full.len(), part.len());
        for (f, p) in full.iter().zip(part) {
            assert!(p.cus.len() <= f.cus.len(), "{p:?} vs {f:?}");
            for (i, c) in p.cus.iter().enumerate() {
                let mut fc = f.cus[i].clone();
                if i + 1 == p.cus.len() && c.mvd == [None, None] {
                    fc.mvd = [None, None];
                }
                assert_eq!(*c, fc);
            }
            if p.complete {
                assert!(f.complete);
                assert_eq!(p.cus, f.cus);
            }
        }
    }

    #[test]
    fn truncation_at_every_byte_gives_a_prefix() {
        let (sps, pps, ph, sh) = p_slice();
        let data = p_slice_data(&sh);
        let full = parse(&sps, &pps, &ph, &sh, &data, &[0]);
        for n in 0..data.len() {
            let part = parse(&sps, &pps, &ph, &sh, &data[..n], &[0]);
            check_prefix(&full, &part);
            assert!(!part.iter().all(|c| c.complete), "{n} bytes");
        }
        // No data at all: the decoder cannot start.
        let none = parse(&sps, &pps, &ph, &sh, &[], &[0]);
        assert_eq!(none[0].stop, Some(Stop::Data));
        assert!(none[1..].iter().all(|c| c.stop.is_none() && !c.complete));
        // slice_data() past the end of the RBSP.
        let past = parse(&sps, &pps, &ph, &sh, &data, &[data.len() + 5]);
        assert_eq!(past[0].stop, Some(Stop::Data));
    }

    /// A neighbour that lies in an unparsed area stops the parse instead of guessing its
    /// context: CTU 1 of [`p_slice`] needs CTU 0's ALF flag.
    #[test]
    fn unknown_neighbour_stops_the_parse() {
        let (sps, pps, ph, sh) = p_slice();
        let aps = HashMap::new();
        let inp = SliceInput {
            sps: &sps,
            pps: &pps,
            ph: &ph,
            sh: &sh,
            alf_aps: &aps,
        };
        let addrs = sh.ctb_addrs();
        let mut p = Parser::new(&inp, &addrs).unwrap();
        let data = p_slice_data(&sh);
        p.dec = ArithDecoder::new(&data);
        p.cur_ctb = 1;
        assert_eq!(p.alf_ctb(1, 1, 0).err(), Some(Stop::UnknownNeighbour));
        p.alf[0] = Some(AlfCtb::default());
        // The left CU is unknown too.
        assert_eq!(p.left_above(0, 32, 0).err(), Some(Stop::UnknownNeighbour));
        // Outside the picture or the slice: unavailable, not unknown.
        assert!(matches!(p.nb(0, -1, 0), Ok(None)));
        assert!(matches!(p.nb(0, 64, 0), Ok(None)));
        p.in_slice[0] = false;
        assert!(matches!(p.nb(0, 0, 0), Ok(None)));
    }

    /// A missing APS that the CTB syntax needs (chroma alternative filters) stops the parse.
    #[test]
    fn missing_chroma_alf_aps_stops_the_parse() {
        let (sps, pps, ph, mut sh) = p_slice();
        sh.alf.cb_enabled_flag = true;
        let mut b = Bins::new(&sh);
        b.ctx(ct::SAO_TYPE_IDX, 0)
            .ctx(ct::ALF_CTB_FLAG, 0)
            .ctx(ct::ALF_CTB_FLAG + 3, 1);
        let data = b.end_with_bits().0;
        let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
        assert_eq!(
            got[0].stop,
            Some(Stop::UnknownParameter("ALF APS of sh_alf_aps_id_chroma"))
        );
    }

    /// Pictures larger than the highest level allows are not parsed (the neighbour map
    /// would be unbounded), and say so.
    #[test]
    fn oversized_picture_is_not_parsed() {
        let (sps, mut pps, ph, sh) = p_slice();
        pps.pps_pic_width_in_luma_samples = 25_000;
        pps.pps_pic_height_in_luma_samples = 25_000;
        let got = parse(&sps, &pps, &ph, &sh, &[0xff; 16], &[0]);
        assert!(matches!(got[0].stop, Some(Stop::UnknownParameter(_))));
        assert!(got.iter().all(|c| !c.complete && c.cus.is_empty()));
    }

    fn node(x0: u32, y0: u32, w: u32, h: u32, mtt: u8) -> Node {
        Node {
            x0,
            y0,
            w,
            h,
            cqt_depth: 0,
            mtt_depth: mtt,
            depth_offset: 0,
            part_idx: 0,
            split: Split::None,
            tree: Tree::Single,
            mode_type: ModeType::All,
        }
    }

    /// 6.4.1-6.4.3 at picture boundaries, by hand, for a 72x40 picture with 32x32 CTUs,
    /// MinCbSizeY 4, MinQtSizeY 8, MaxBtSizeY 32, MaxTtSizeY 32, MaxMttDepth 3.
    #[test]
    fn allowed_splits_at_picture_boundaries() {
        let (mut sps, mut pps, mut ph, sh) = p_slice();
        sps.sps_log2_ctu_size_minus5 = 0;
        pps.pps_pic_width_in_luma_samples = 72;
        pps.pps_pic_height_in_luma_samples = 40;
        ph.partition = PhPartition {
            log2_diff_min_qt_min_cb_inter_slice: 1,
            max_mtt_hierarchy_depth_inter_slice: 3,
            log2_diff_max_bt_min_qt_inter_slice: 2,
            log2_diff_max_tt_min_qt_inter_slice: 2,
            ..PhPartition::default()
        };
        let aps = HashMap::new();
        let inp = SliceInput {
            sps: &sps,
            pps: &pps,
            ph: &ph,
            sh: &sh,
            alf_aps: &aps,
        };
        let p = Parser::new(&inp, &[0]).unwrap();
        let a = |n: Node| {
            let s = p.allowed_splits(&n);
            (s.qt, s.bth, s.btv, s.tth, s.ttv)
        };
        // Inside the picture: everything.
        assert_eq!(a(node(0, 0, 32, 32, 0)), (true, true, true, true, true));
        // CTU (64, 0) crosses the right edge only (x 64..96 > 72): no TT, no horizontal BT
        // (y0 + h <= height); vertical BT allowed (h <= 64), QT allowed.
        assert_eq!(a(node(64, 0, 32, 32, 0)), (true, false, true, false, false));
        // CTU (0, 32) crosses the bottom edge only: no vertical BT, no TT.
        assert_eq!(a(node(0, 32, 32, 32, 0)), (true, true, false, false, false));
        // CTU (64, 32) crosses both and is wider than MinQtSizeY: QT only.
        assert_eq!(
            a(node(64, 32, 32, 32, 0)),
            (true, false, false, false, false)
        );
        // An 8x8 node across both edges at MinQtSizeY: no QT (w <= MinQtSizeY), and the
        // both-edges rule (cbWidth > MinQtSizeY) does not apply, so the bottom-edge rules
        // leave horizontal BT only.
        assert_eq!(a(node(68, 36, 8, 8, 0)), (false, true, false, false, false));
        // After an MTT split: no QT; at MaxMttDepth: no MTT either.
        assert!(!a(node(0, 0, 16, 16, 1)).0);
        assert_eq!(
            a(node(0, 0, 16, 16, 3)),
            (false, false, false, false, false)
        );
        // 8 wide: no vertical TT (w <= 2 * MinCbSizeY); 4 wide: no vertical BT either.
        assert_eq!(a(node(0, 0, 8, 16, 1)), (false, true, true, true, false));
        assert_eq!(a(node(0, 0, 4, 16, 1)), (false, true, false, true, false));
    }

    fn b_slice_all_tools() -> (Sps, Pps, PictureHeader, SliceHeader) {
        let (mut sps, mut pps, mut ph, mut sh) = p_slice();
        sps.sps_affine_enabled_flag = true;
        sps.sps_6param_affine_enabled_flag = true;
        sps.sps_affine_amvr_enabled_flag = true;
        sps.sps_amvr_enabled_flag = true;
        sps.sps_mmvd_enabled_flag = true;
        sps.sps_ciip_enabled_flag = true;
        sps.sps_gpm_enabled_flag = true;
        sps.sps_bcw_enabled_flag = true;
        sps.sps_sbtmvp_enabled_flag = true;
        sps.sps_smvd_enabled_flag = true;
        sps.sps_ibc_enabled_flag = true;
        sps.sps_palette_enabled_flag = true;
        sps.alf.ccalf_enabled_flag = true;
        pps.pps_pic_width_in_luma_samples = 72;
        pps.pps_pic_height_in_luma_samples = 40;
        ph.partition = PhPartition {
            log2_diff_min_qt_min_cb_inter_slice: 1,
            max_mtt_hierarchy_depth_inter_slice: 3,
            log2_diff_max_bt_min_qt_inter_slice: 2,
            log2_diff_max_tt_min_qt_inter_slice: 2,
            ..PhPartition::default()
        };
        ph.ph_temporal_mvp_enabled_flag = true;
        sh.sh_slice_type = SliceType::B;
        sh.num_ref_idx_active = [2, 2];
        sh.sh_sao_chroma_used_flag = true;
        sh.alf.cc_cb_enabled_flag = true;
        sh.pic_width_in_ctbs = 3;
        sh.ctb_rects = vec![CtbRect {
            x0: 0,
            x1: 3,
            y0: 0,
            y1: 2,
        }];
        (sps, pps, ph, sh)
    }

    /// Structure of what any data gives: no panic, one entry per CTB, CUs inside their
    /// CTU and the picture, and a complete CTU tiled exactly by its CUs.
    fn check_structure(sps: &Sps, pps: &Pps, got: &[ParsedCtu], n_ctbs: usize) {
        assert_eq!(got.len(), n_ctbs);
        let ctb = sps.ctu_size();
        let (pw, ph) = (
            pps.pps_pic_width_in_luma_samples,
            pps.pps_pic_height_in_luma_samples,
        );
        let wc = pw.div_ceil(ctb);
        for c in got {
            let (cx, cy) = ((c.addr % wc) * ctb, (c.addr / wc) * ctb);
            let mut covered = vec![false; (ctb * ctb) as usize];
            for u in c.cus.iter().filter(|u| u.tree != Tree::DualChroma) {
                assert!(u.w >= 4 && u.h >= 4 && u.w.is_power_of_two() && u.h.is_power_of_two());
                assert!(u.x >= cx && u.y >= cy && u.x + u.w <= cx + ctb && u.y + u.h <= cy + ctb);
                assert!(u.x < pw && u.y < ph, "{u:?}");
                for y in u.y - cy..u.y - cy + u.h {
                    for x in u.x - cx..u.x - cx + u.w {
                        let i = (y * ctb + x) as usize;
                        assert!(!covered[i], "overlap {u:?}");
                        covered[i] = true;
                    }
                }
            }
            if c.complete {
                for y in 0..ctb.min(ph - cy) {
                    for x in 0..ctb.min(pw - cx) {
                        assert!(covered[(y * ctb + x) as usize], "hole at {x},{y} in {c:?}");
                    }
                }
            } else if c.stop.is_none() && !c.cus.is_empty() {
                panic!("CUs in an incomplete CTU without a reason: {c:?}");
            }
        }
    }

    proptest! {
        #[test]
        fn arbitrary_data_p_slice(data in proptest::collection::vec(any::<u8>(), 0..64)) {
            let (sps, pps, ph, sh) = p_slice();
            let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
            check_structure(&sps, &pps, &got, 4);
        }

        #[test]
        fn arbitrary_data_b_slice_all_tools(
            data in proptest::collection::vec(any::<u8>(), 0..256),
            cabac_init in any::<bool>(),
            qp in 0i32..64,
        ) {
            let (sps, pps, ph, mut sh) = b_slice_all_tools();
            sh.sh_cabac_init_flag = cabac_init;
            sh.slice_qp_y = qp;
            let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
            check_structure(&sps, &pps, &got, 6);
        }
    }
}
