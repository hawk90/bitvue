//! `slice_data()` (H.266 7.3.11.1) of one slice, parsed with the CABAC of 9.3:
//! `coding_tree_unit()` (7.3.11.2) with `sao()` (7.3.11.3) and the ALF/CC-ALF CTB syntax
//! (`loop_filter`), `coding_tree()` (7.3.11.4) with every split (`split`),
//! `dual_tree_implicit_qt_split()` and `mode_constraint`, and every `coding_unit()` (7.3.11.5):
//! the prediction mode, the intra prediction syntax (BDPCM, MIP, MRL, ISP, MPM, CCLM, chroma
//! mode; `intra`), `merge_data()` (7.3.11.7) and the AMVP syntax with `mvd_coding()` (7.3.11.8;
//! `inter`), `cu_coded_flag`, SBT, ACT,
//! `transform_tree()`/`transform_unit()` (7.3.11.9-10) with `cu_qp_delta`, the chroma QP
//! offset and joint Cb-Cr residual, `residual_coding()` and `residual_ts_coding()`
//! (7.3.11.11; `residual`), `lfnst_idx` and `mts_idx` (`transform`). Each coding unit gets
//! its QpY (8.7.1). The slice-level values the parse uses come from `derived`.
//!
//! Palette coding (7.3.11.6) is not implemented: a palette coding unit ends the parse of the
//! substream there. The CU whose prediction mode was read is still reported, the rest of the
//! substream is not; a CTU whose syntax was not read to its end is incomplete. A neighbour
//! that the context selection (9.3.4.2) needs but that lies in such an unparsed area stops the
//! parse the same way, and so does a WPP row whose synchronization CTU (9.3.1, the CTU above)
//! was not completed. A new substream (tile, WPP row) starts again from its entry point.
//!
//! Motion vectors are not derived (8.5.2): only the parsed MVDs are reported.

mod derived;
mod inter;
mod intra;
mod loop_filter;
mod residual;
mod split;
mod transform;

use crate::aps::AlfAps;
use crate::cabac::{ArithDecoder, Context};
use crate::cabac_tables as ct;
use crate::pps::{Pps, TileLayout};
use crate::slice::{PictureHeader, SliceHeader, SliceType};
use crate::sps::Sps;
use std::collections::HashMap;
use std::fmt::Write as _;

/// `CuPredMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CuMode {
    Inter,
    #[default]
    Intra,
    Ibc,
    Palette,
}

/// `treeType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tree {
    #[default]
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
    /// `ref_idx_l0` / `ref_idx_l1` of an inter AMVP CU, for the lists it uses: as coded, 0 when
    /// one reference is active (not coded, 7.4.11.7), or `RefIdxSymL0/L1` with `sym_mvd_flag`.
    /// `None` for merge, skip, intra, IBC and palette CUs and for lists not used.
    pub ref_idx: [Option<u8>; 2],
    /// QpY (8.7.1); for the chroma CU of a dual or local dual tree the QpY of the luma CU
    /// covering its centre. `None` when the parse stopped inside the CU.
    pub qp: Option<i32>,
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
    /// Syntax this parser does not implement (palette coding).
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
    /// A value outside the range the standard allows (a non-conforming or misparsed
    /// substream).
    Invalid(&'static str),
}

impl Stop {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Stop::Data => "data ended or arithmetic decoder could not start",
            Stop::Unsupported(s) | Stop::UnknownParameter(s) | Stop::Invalid(s) => s,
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
    /// `intra_mip_flag`.
    mip: bool,
    /// `IntraSubPartitionsSplitType` != ISP_NO_SPLIT.
    isp: bool,
    /// QpY.
    qp: i8,
    /// The splits from the CTU root to the CU, 3 bits per depth ([`Split`] as u32), and
    /// their number.
    series: u32,
    depth: u8,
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
    /// `MaxTbSizeY`, `MaxTsSize`.
    max_tb: u32,
    max_ts: u32,
    /// `CuQpDeltaSubdiv`, `CuChromaQpOffsetSubdiv`.
    dqp_subdiv: u32,
    cqo_subdiv: u32,
    /// An I slice with `sps_qtbtt_dual_tree_intra_flag`.
    dual_i: bool,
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
    /// The quantization group state of the luma or single tree (0) and of the chroma tree of a
    /// dual tree (1).
    qs: [QgState; 2],
    /// `StatCoeff` (9.3.3.11, persistent Rice adaptation) per colour component.
    stat_coeff: [u32; 3],
    /// The element trace (`vtm_oracle_tests`), when asked for.
    trace: Option<String>,
    /// Bits of the slice data before the current substream's decoder, for the trace.
    trace_base: usize,
    /// Which contexts a bin was decoded with, when asked for.
    cov: Option<Vec<bool>>,
    substream: usize,
}

/// The quantization group state of a tree (7.3.11.4, 8.7.1): `qPY_PREV` / the QpY of the
/// previous CU, whether a quantization group started and has no CU yet, `IsCuQpDeltaCoded`,
/// `IsCuChromaQpOffsetCoded`.
#[derive(Debug, Clone, Copy, Default)]
struct QgState {
    qp: i32,
    qg_start: bool,
    dqp_coded: bool,
    cqo_coded: bool,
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
        let d = derived::derive(inp);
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
            qs: [QgState::default(); 2],
            stat_coeff: [0; 3],
            trace: None,
            trace_base: 0,
            cov: None,
            substream: 0,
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
        if let Some(c) = self.cov.as_mut() {
            c[ctx] = true;
        }
        let dec = self.dec.as_mut().ok_or(Stop::Data)?;
        dec.decision(&mut self.ctx[ctx])
            .map(|b| b == 1)
            .ok_or(Stop::Data)
    }

    /// Appends ` <tag>=<value>` to the trace.
    fn tr(&mut self, tag: &str, v: impl std::fmt::Display) {
        if let Some(t) = self.trace.as_mut() {
            let _ = write!(t, " {tag}={v}");
        }
    }

    /// Starts a trace line (`T` or `U` and its fields) followed by the arithmetic decoder's
    /// position in the slice data's current substream, `ivlCurrRange` and `ivlOffset`.
    fn tr_line(&mut self, head: std::fmt::Arguments) {
        let state = self.dec.as_ref().map(|d| d.state());
        if let Some(t) = self.trace.as_mut() {
            let _ = write!(t, "\n{head}");
            if let Some((bits, range, offset)) = state {
                let _ = write!(t, " @{},{range},{offset}", bits + self.trace_base);
            }
        }
    }

    fn bypass(&mut self) -> R<bool> {
        self.dec()?.bypass().map(|b| b == 1).ok_or(Stop::Data)
    }

    fn bypass_bits(&mut self, n: u32) -> R<u32> {
        self.dec()?.bypass_bits(n).ok_or(Stop::Data)
    }

    /// TR binarization (9.3.3.3, cRiceParam 0) with the first bin context coded with `ctx`
    /// and the rest bypass coded (or all with `ctx` when `all_ctx`).
    fn tr_bins(&mut self, c_max: u32, ctx: usize, all_ctx: bool) -> R<u32> {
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

    fn store_cu(&mut self, cu: &ParsedCu, info: &CuInfo, qp: i32) {
        self.fill(
            cu,
            Cell {
                known: true,
                w: cu.w as u16,
                h: cu.h as u16,
                cqt_depth: cu.cqt_depth,
                mode: Some(cu.mode),
                skip: cu.skip,
                subblock_or_affine: info.subblock_or_affine,
                mip: info.mip,
                isp: info.isp != 0,
                qp: qp.clamp(-128, 127) as i8,
                series: info.series,
                depth: info.depth,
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
        let substream = self.substream;
        self.tr_line(format_args!("T {addr} {substream}"));
        // A new CUCtx per CTU and tree (VTM's coding_tree_unit()): QpY carries over.
        for q in &mut self.qs {
            *q = QgState {
                qp: q.qp,
                ..QgState::default()
            };
        }
        let sh = self.sh();
        if sh.sh_sao_luma_used_flag || sh.sh_sao_chroma_used_flag {
            self.sao(rx, ry)?;
        }
        self.alf_ctb(addr, rx, ry)?;
        let root = Node {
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
            subdiv: 0,
            qg: true,
            qgc: true,
            series: 0,
            depth: 0,
        };
        if self.d.dual_i {
            self.dual_tree_implicit_qt_split(root)
        } else {
            self.coding_tree(root)
        }
    }

    /// `dual_tree_implicit_qt_split()` (7.3.11.3): a node larger than 64 splits in four
    /// (VTM traces it as a quad split), a 64x64 or smaller node is coded as a luma tree then a
    /// chroma tree.
    fn dual_tree_implicit_qt_split(&mut self, n: Node) -> R<()> {
        if n.w > 64 {
            self.qg_reset(&n, true);
            self.tr("sp", Split::Qt as u32);
            let half = n.w / 2;
            let child = |x0, y0| Node {
                x0,
                y0,
                w: half,
                h: half,
                cqt_depth: n.cqt_depth + 1,
                subdiv: n.subdiv + 2,
                qg: n.qg && u32::from(n.subdiv) + 2 <= self.d.dqp_subdiv,
                qgc: n.qgc && u32::from(n.subdiv) + 2 <= self.d.cqo_subdiv,
                series: intra::push_split(n.series, n.depth, Split::Qt),
                depth: n.depth + 1,
                ..n
            };
            let (x1, y1) = (n.x0 + half, n.y0 + half);
            let kids = [
                child(n.x0, n.y0),
                child(x1, n.y0),
                child(n.x0, y1),
                child(x1, y1),
            ];
            for k in kids {
                if k.x0 < self.d.pic_w && k.y0 < self.d.pic_h {
                    self.dual_tree_implicit_qt_split(k)?;
                }
            }
            return Ok(());
        }
        for tree in [Tree::DualLuma, Tree::DualChroma] {
            self.coding_tree(Node { tree, ..n })?;
        }
        Ok(())
    }

    /// The start of a quantization group at node `n` (7.3.11.4: `IsCuQpDeltaCoded`,
    /// `IsCuChromaQpOffsetCoded` reset): the luma group of a luma or single tree node, the
    /// chroma QP offset group of the node's tree and, at a dual tree's implicit split
    /// (`both`), of the chroma tree too.
    fn qg_reset(&mut self, n: &Node, both: bool) {
        if self.inp.pps.pps_cu_qp_delta_enabled_flag && n.qg && n.tree != Tree::DualChroma {
            self.qs[0].qg_start = true;
            self.qs[0].dqp_coded = false;
        }
        if self.sh().sh_cu_chroma_qp_offset_enabled_flag && n.qgc {
            self.qs[self.qg_idx(n.tree)].cqo_coded = false;
            if both {
                self.qs[1].cqo_coded = false;
            }
        }
    }

    /// The quantization group state of tree `tree`: the chroma tree of a dual tree has its
    /// own, a local dual tree shares the luma one.
    fn qg_idx(&self, tree: Tree) -> usize {
        usize::from(tree == Tree::DualChroma && self.d.dual_i)
    }

    /// `coding_tree()` (7.3.11.4).
    fn coding_tree(&mut self, n: Node) -> R<()> {
        self.qg_reset(&n, false);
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
                let flag = self.bin(ct::NON_INTER_FLAG + inc)?;
                self.tr("mc", u8::from(flag));
                if flag {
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
        // cbSubdiv of the first child (7.3.11.4): +2 for a quad or ternary split, +1 binary;
        // the middle part of a ternary split +1.
        let first_inc = if matches!(split, Split::BtHor | Split::BtVer) {
            1
        } else {
            2
        };
        let (qg, qgc) = (
            n.qg && u32::from(n.subdiv) + first_inc <= self.d.dqp_subdiv,
            n.qgc && u32::from(n.subdiv) + first_inc <= self.d.cqo_subdiv,
        );
        let series = intra::push_split(n.series, n.depth, split);
        let tt = matches!(split, Split::TtHor | Split::TtVer);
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
            subdiv: n.subdiv + first_inc as u8 - u8::from(tt && part_idx == 1),
            qg,
            qgc,
            series,
            depth: n.depth + 1,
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
                self.tr("sk", u8::from(skip));
            }
            let intra = if !skip && !is_i && !is_4x4 && mode_type == ModeType::All {
                let (l, t) = self.left_above(ch, n.x0, n.y0)?;
                let f = |c: Option<Cell>| c.is_some_and(|c| c.mode == Some(CuMode::Intra));
                let b = self.bin(ct::PRED_MODE_FLAG + usize::from(f(l) || f(t)))?;
                self.tr("pm", u8::from(b));
                b
            } else {
                is_4x4 || mode_type == ModeType::Intra || (mode_type != ModeType::Inter && is_i)
            };
            mode = if intra { CuMode::Intra } else { CuMode::Inter };
            let read_ibc = ((is_i && !skip)
                || (!is_i
                    && (mode != CuMode::Intra
                        || ((is_4x4 || mode_type == ModeType::Intra) && !skip))))
                && le64
                && mode_type != ModeType::Inter
                && sps.sps_ibc_enabled_flag
                && n.tree != Tree::DualChroma;
            let ibc = if read_ibc {
                let (l, t) = self.left_above(ch, n.x0, n.y0)?;
                let f =
                    |c: Option<Cell>| usize::from(c.is_some_and(|c| c.mode == Some(CuMode::Ibc)));
                let b = self.bin(ct::PRED_MODE_IBC_FLAG + f(l) + f(t))?;
                self.tr("ibc", u8::from(b));
                b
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
        {
            let b = self.bin(ct::PRED_MODE_PLT_FLAG)?;
            self.tr("plt", u8::from(b));
            if b {
                mode = CuMode::Palette;
            }
        }
        Ok((skip, mode))
    }

    /// `coding_unit()` (7.3.11.5).
    fn coding_unit(&mut self, n: &Node) -> R<()> {
        let (w, h) = (n.w, n.h);
        let tree_code = match n.tree {
            Tree::Single => 0,
            Tree::DualLuma => 1,
            Tree::DualChroma => 2,
        };
        self.tr_line(format_args!("U {tree_code} {} {} {w} {h}", n.x0, n.y0));
        let is_i = self.is_i();
        let mut mode_type = n.mode_type;
        if is_i && (w > 64 || h > 64) {
            mode_type = ModeType::Intra;
        }
        let qp = self.cu_qp_start(n)?;
        let (skip, mode) = self.cu_pred_mode(n, is_i, mode_type)?;
        self.tr(
            "md",
            match mode {
                CuMode::Inter => 0,
                CuMode::Intra => 1,
                CuMode::Ibc => 2,
                CuMode::Palette => 3,
            },
        );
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
            ref_idx: [None, None],
            qp: None,
        };
        let mut info = CuInfo {
            x: n.x0,
            y: n.y0,
            w,
            h,
            tree: n.tree,
            mode,
            series: n.series,
            depth: n.depth,
            ..CuInfo::default()
        };
        let r = self.cu_syntax(n, &mut cu, &mut info);
        if let Err(e) = r {
            if mode == CuMode::Palette {
                // The mode was read; what follows is palette coding (not parsed). Later
                // substreams may still use the CU as a neighbour.
                self.store_cu(&cu, &info, qp);
            }
            self.cus.push(cu);
            return Err(e);
        }
        let qp = if n.tree == Tree::DualChroma {
            qp
        } else {
            self.qs[0].qp
        };
        cu.qp = Some(qp);
        self.tr("qp", qp);
        self.store_cu(&cu, &info, qp);
        self.cus.push(cu);
        Ok(())
    }

    /// QpY at the start of a coding unit (VTM's coding_tree() before coding_unit()): a
    /// luma or single tree CU that starts a quantization group predicts it (8.7.1); a chroma
    /// CU of a dual or local dual tree takes the QpY of the luma CU covering its centre.
    fn cu_qp_start(&mut self, n: &Node) -> R<i32> {
        if n.tree == Tree::DualChroma {
            if !self.inp.pps.pps_cu_qp_delta_enabled_flag {
                return Ok(self.qs[self.qg_idx(n.tree)].qp);
            }
            let (sw, shh) = (self.d.sub_wc, self.d.sub_hc);
            let lx = (n.x0 / sw + n.w / sw / 2) * sw;
            let ly = (n.y0 / shh + n.h / shh / 2) * shh;
            let c = self.cells[0][(ly as usize / 4) * self.w4 + lx as usize / 4];
            return if c.known {
                Ok(i32::from(c.qp))
            } else {
                Err(Stop::UnknownNeighbour)
            };
        }
        if self.qs[0].qg_start {
            self.qs[0].qg_start = false;
            self.qs[0].qp = self.predict_qp(n.x0, n.y0)?;
        }
        Ok(self.qs[0].qp)
    }

    /// `qPY_PRED` (8.7.1) of a quantization group at (`x0`, `y0`): the QpY of the CU above for
    /// the first group of a CTB row of a tile when that CU is available, else the mean of the
    /// left and above CUs' QpY where they lie in the current CTB and `qPY_PREV` where not.
    fn predict_qp(&self, x0: u32, y0: u32) -> R<i32> {
        let mask = (1u32 << self.d.ctb_log2) - 1;
        let prev = self.qs[0].qp;
        let w = self.tiles.pic_width_in_ctbs.max(1);
        let rx = self.cur_ctb % w;
        let first_col = rx == self.tiles.col_bd[self.tile_of(self.cur_ctb).0];
        let (xi, yi) = (i64::from(x0), i64::from(y0));
        if first_col && x0 & mask == 0 && y0 & mask == 0 {
            if let Some(c) = self.nb(0, xi, yi - 1)? {
                return Ok(i32::from(c.qp));
            }
        }
        let qp_at = |p: &Self, x: i64, y: i64| -> R<i32> {
            Ok(p.nb(0, x, y)?.map_or(prev, |c| i32::from(c.qp)))
        };
        let a = if y0 & mask != 0 {
            qp_at(self, xi, yi - 1)?
        } else {
            prev
        };
        let b = if x0 & mask != 0 {
            qp_at(self, xi - 1, yi)?
        } else {
            prev
        };
        Ok((a + b + 1) >> 1)
    }

    /// The syntax of a coding unit after its prediction mode.
    fn cu_syntax(&mut self, n: &Node, cu: &mut ParsedCu, info: &mut CuInfo) -> R<()> {
        let mode = cu.mode;
        match mode {
            CuMode::Palette => return Err(Stop::Unsupported("palette coding")),
            CuMode::Intra => {
                self.act_flag(info)?;
                self.intra_pred(info)?;
                return self.cu_residual(info);
            }
            CuMode::Inter | CuMode::Ibc if n.tree == Tree::DualChroma => {
                // Not reachable for conforming streams: chroma trees are intra.
                return Err(Stop::Unsupported("inter CU in a chroma tree"));
            }
            _ => {}
        }
        if !cu.skip {
            cu.merge = self.bin(ct::GENERAL_MERGE_FLAG)?;
            self.tr("mf", u8::from(cu.merge));
        }
        let (subblock_or_affine, ciip) = if cu.merge {
            self.merge_data(cu)?
        } else if mode == CuMode::Ibc {
            (self.ibc_amvp(cu)?, false)
        } else {
            (self.amvp(cu)?, false)
        };
        info.subblock_or_affine = subblock_or_affine;
        info.ciip = ciip;
        if cu.skip {
            return Ok(());
        }
        let coded = if !cu.merge {
            let c = self.bin(ct::CU_CODED_FLAG)?;
            self.tr("rc", u8::from(c));
            c
        } else {
            true
        };
        if !coded {
            return Ok(());
        }
        self.sbt_mode(info)?;
        self.act_flag(info)?;
        self.cu_residual(info)
    }
}

/// The syntax of a coding unit that its residual coding and later CUs depend on.
#[derive(Debug, Clone, Copy, Default)]
struct CuInfo {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    tree: Tree,
    mode: CuMode,
    series: u32,
    depth: u8,
    subblock_or_affine: bool,
    ciip: bool,
    /// `cu_act_enabled_flag`.
    act: bool,
    /// BDPCM of luma and chroma: 0 off, 1 horizontal, 2 vertical.
    bdpcm: [u8; 2],
    mip: bool,
    /// `intra_luma_ref_idx`.
    mrl: u8,
    /// 0 no split, 1 horizontal, 2 vertical.
    isp: u8,
    /// SBT type (1 vertical half, 2 horizontal half, 3 vertical quarter, 4 horizontal
    /// quarter) and `cu_sbt_pos_flag`.
    sbt: Option<(u8, bool)>,
    lfnst: u8,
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
    /// `cbSubdiv`, and whether a luma (`qgOnY`) and a chroma QP offset (`qgOnC`)
    /// quantization group may start here (7.3.11.4).
    subdiv: u8,
    qg: bool,
    qgc: bool,
    /// The splits from the CTU root to this node (3 bits each) and their number.
    series: u32,
    depth: u8,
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
    // qPY_PREV at the start of a slice, tile or CTB row of a tile with WPP (8.7.1), and the
    // Rice statistics (VTM resets them at every substream, after a WPP synchronization too).
    let qp = p.sh().slice_qp_y;
    p.qs = [QgState {
        qp,
        ..QgState::default()
    }; 2];
    let sps = p.sps();
    let stat = if sps.sps_persistent_rice_adaptation_enabled_flag && sps.bit_depth() > 10 {
        2 * (31 - u32::from(sps.bit_depth() - 10).leading_zeros())
    } else {
        0
    };
    p.stat_coeff = [stat; 3];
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
    parse_slice(inp, rbsp, starts, false).0
}

/// What [`parse_slice_data_traced`] gives besides the CTUs: the element trace (the lines after
/// the `S` line of the VTM trace fixture) and which contexts were used, in `initType`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct SliceTrace {
    pub text: String,
    pub used: Vec<bool>,
    pub init_type: usize,
}

/// [`parse_slice_data`] with the element trace of `vtm_oracle_tests` and the contexts used.
#[cfg(test)]
pub(crate) fn parse_slice_data_traced(
    inp: &SliceInput,
    rbsp: &[u8],
    starts: &[usize],
) -> (Vec<ParsedCtu>, SliceTrace) {
    let (ctus, trace) = parse_slice(inp, rbsp, starts, true);
    (ctus, trace.expect("traced"))
}

#[cfg_attr(not(test), allow(unused_variables))]
fn parse_slice(
    inp: &SliceInput,
    rbsp: &[u8],
    starts: &[usize],
    traced: bool,
) -> (Vec<ParsedCtu>, Option<SliceTrace>) {
    let sps = inp.sps;
    let sh = inp.sh;
    let addrs = sh.ctb_addrs();
    let Some(mut p) = Parser::new(inp, &addrs) else {
        return (unparsed_picture(&addrs), None);
    };
    if traced {
        p.trace = Some(String::new());
        p.cov = Some(vec![false; ct::NUM_CTX]);
    }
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
            // The trace numbers substreams by entry point (VTM's), 0 without entry points.
            p.substream = if starts.len() > 1 { substream } else { 0 };
            // The trace counts bits per substream with entry points (VTM extracts each), from
            // the start of the slice data without.
            p.trace_base = match (starts.len() > 1, sub_start, starts.first()) {
                (false, Some(s), Some(&s0)) => 8 * s.saturating_sub(s0),
                _ => 0,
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
    #[cfg(test)]
    if traced {
        let trace = SliceTrace {
            text: p.trace.take().unwrap_or_default(),
            used: p.cov.take().unwrap_or_default(),
            init_type: ct::init_type(sh.sh_slice_type, sh.sh_cabac_init_flag),
        };
        return (out, Some(trace));
    }
    (out, None)
}

#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vtm_oracle_tests;
