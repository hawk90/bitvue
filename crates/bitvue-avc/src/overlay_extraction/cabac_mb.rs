//! CABAC slice data (7.3.4) and macroblock layer (7.3.5) of a frame or field picture without
//! MBAFF: every syntax element of every macroblock, residual included, with the binarizations
//! of 9.3.2 and the context index selection of 9.3.3.1, for ChromaArrayType 0 to 3.
//!
//! The walk used to read only the mb_skip_flag run a P or B slice starts with and stopped at the
//! first coded macroblock (#1022); every I slice and every picture with a coded macroblock was
//! Unverified or Scaffold. `jm_oracle_tests` compares every syntax element (and the engine's
//! codIRange, codIOffset and bit position at each macroblock) with the reference decoder's trace
//! on the CABAC clips in test_data.
//!
//! What a macroblock leaves for its right and lower neighbours ([`MbState`]) is kept per
//! macroblock of the slice; a neighbour outside the slice is not available (6.4.9 without
//! slice groups: the slice is the consecutive addresses from first_mb_in_slice).

use crate::slice::SliceType;

use super::cabac::{cabac_init_ctx, CabacDecoder};
use super::cabac_init::{CABAC_INIT_MN, LAST8X8, SIG8X8_FIELD, SIG8X8_FRAME};
use super::slice_mbs::{
    b_mb_type, block_xy, i_mb_type, p_mb_type, skipped_mb, sub_mb_type, MbSyntaxKind, Pred,
    SliceParams, Trace,
};
use super::types::*;

/// ctxIdxOffset of coded_block_flag by ctxBlockCat (Table 9-34) plus ctxIdxBlockCatOffset
/// (Table 9-40).
const CBF: [usize; 14] = [
    85, 89, 93, 97, 101, 1012, 460, 464, 468, 1016, 472, 476, 480, 1020,
];
/// significant_coeff_flag, [frame coded, field coded][ctxBlockCat].
const SIG: [[usize; 14]; 2] = [
    [
        105, 120, 134, 149, 152, 402, 484, 499, 513, 660, 528, 543, 557, 718,
    ],
    [
        277, 292, 306, 321, 324, 436, 776, 791, 805, 675, 820, 835, 849, 733,
    ],
];
/// last_significant_coeff_flag, [frame coded, field coded][ctxBlockCat].
const LAST: [[usize; 14]; 2] = [
    [
        166, 181, 195, 210, 213, 417, 572, 587, 601, 690, 616, 631, 645, 748,
    ],
    [
        338, 353, 367, 382, 385, 451, 864, 879, 893, 699, 908, 923, 937, 757,
    ],
];
/// coeff_abs_level_minus1.
const ABS: [usize; 14] = [
    227, 237, 247, 257, 266, 426, 952, 962, 972, 708, 982, 992, 1002, 766,
];

/// ctxBlockCat of the Intra16x16DCLevel, Intra16x16ACLevel, 4x4 and 8x8 blocks of luma, Cb and
/// Cr (Table 9-42; Cb and Cr with ChromaArrayType 3).
const LUMA_CATS: [[usize; 4]; 3] = [[0, 1, 2, 5], [6, 7, 8, 9], [10, 11, 12, 13]];

/// The trace letter of each ctxBlockCat's blocks (`scripts/avc_jm_trace_fixture.py`).
const KIND: [char; 14] = [
    'D', 'E', 'L', 'C', 'A', 'B', 'F', 'G', 'U', 'M', 'H', 'K', 'V', 'N',
];

/// Test-only record of the ctxIdx decoded on this thread between [`coverage::start`] and
/// [`coverage::finish`].
#[cfg(test)]
pub(super) mod coverage {
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    thread_local! {
        static HITS: RefCell<Option<BTreeSet<usize>>> = const { RefCell::new(None) };
    }

    pub(in crate::overlay_extraction) fn start() {
        HITS.with(|h| *h.borrow_mut() = Some(BTreeSet::new()));
    }

    pub(in crate::overlay_extraction) fn finish() -> BTreeSet<usize> {
        HITS.with(|h| h.borrow_mut().take().unwrap_or_default())
    }

    pub(super) fn hit(ctx_idx: usize) {
        HITS.with(|h| {
            if let Some(hits) = h.borrow_mut().as_mut() {
                hits.insert(ctx_idx);
            }
        });
    }
}

/// The engine with the slice's context variables.
struct Engine<'a> {
    d: CabacDecoder<'a>,
    ctx: [(u8, u8); 1024],
}

impl Engine<'_> {
    /// One bin with the context variable `ctx_idx` (DecodeDecision).
    fn bin(&mut self, ctx_idx: usize) -> Option<u8> {
        #[cfg(test)]
        coverage::hit(ctx_idx);
        self.d.decode_bin(&mut self.ctx[ctx_idx])
    }

    fn bypass(&mut self) -> Option<u8> {
        self.d.decode_bypass()
    }

    fn terminate(&mut self) -> Option<bool> {
        self.d.decode_terminate()
    }

    /// The bins of a unary (U) or truncated unary (TU, `max`) value after its first bin 1: each
    /// with context `ctx_idx(binIdx)`. Returns the value (the number of bins 1).
    fn unary_rest(&mut self, max: u32, ctx_idx: impl Fn(u32) -> usize) -> Option<u32> {
        let mut v = 1;
        while v < max && self.bin(ctx_idx(v))? == 1 {
            v += 1;
        }
        Some(v)
    }

    /// The k-th order Exp-Golomb suffix of UEGk (9.3.2.3) in bypass bins. `None` past a length
    /// no conformant value has.
    fn exp_golomb(&mut self, mut k: u32) -> Option<u32> {
        let mut v = 0u32;
        while self.bypass()? == 1 {
            v = v.checked_add(1 << k)?;
            k += 1;
            if k > 24 {
                return None;
            }
        }
        while k > 0 {
            k -= 1;
            v += u32::from(self.bypass()?) << k;
        }
        Some(v)
    }
}

/// What a macroblock leaves for the context index selection of its neighbours (9.3.3.1.1).
#[derive(Clone)]
struct MbState {
    skip: bool,
    pcm: bool,
    intra: bool,
    /// I_NxN (mb_type ctxIdxInc in I slices, 9.3.3.1.1.3).
    i_nxn: bool,
    /// B_Skip or B_Direct_16x16 (mb_type ctxIdxInc in B slices).
    b_direct: bool,
    cbp_luma: u8,
    cbp_chroma: u8,
    transform_8x8: bool,
    /// intra_chroma_pred_mode != 0.
    chroma_pred: bool,
    /// refIdxLX per 8x8 quadrant; -1 where the partition does not use list X or is direct or the
    /// macroblock is intra.
    ref_idx: [[i8; 4]; 2],
    /// |mvd_lX| of each 4x4 block (raster), horizontal and vertical.
    mvd: [[[u32; 2]; 16]; 2],
    /// coded_block_flag of the Intra16x16DCLevel (luma, and Cb / Cr with ChromaArrayType 3) or
    /// of the chroma DC blocks (Cb, Cr).
    cbf_dc: [bool; 3],
    /// coded_block_flag of each 4x4 block, raster in the plane's block grid (4x4 luma and
    /// ChromaArrayType 3 Cb / Cr, 2x2 or 2x4 chroma AC); an 8x8 block sets its four.
    cbf: [[bool; 16]; 3],
    /// coded_block_flag of each 8x8 block (ChromaArrayType 3, transform_size_8x8_flag 1).
    cbf8: [[bool; 4]; 3],
}

impl MbState {
    fn new(intra: bool) -> Self {
        MbState {
            skip: false,
            pcm: false,
            intra,
            i_nxn: false,
            b_direct: false,
            cbp_luma: 0,
            cbp_chroma: 0,
            transform_8x8: false,
            chroma_pred: false,
            ref_idx: [[-1; 4]; 2],
            mvd: [[[0; 2]; 16]; 2],
            cbf_dc: [false; 3],
            cbf: [[false; 16]; 3],
            cbf8: [[false; 4]; 3],
        }
    }

    /// P_Skip (refIdxL0 0) or B_Skip (direct).
    fn skipped(b_slice: bool) -> Self {
        let mut s = MbState::new(false);
        s.skip = true;
        s.b_direct = b_slice;
        if !b_slice {
            s.ref_idx[0] = [0; 4];
        }
        s
    }
}

/// The [`MbState`] of every macroblock of the slice read so far.
struct Neighbours {
    first_mb: u32,
    width: u32,
    mbs: Vec<MbState>,
}

impl Neighbours {
    /// mbAddrA (left) or mbAddrB (above) when available (6.4.9, non-MBAFF).
    fn get(&self, mb_addr: u32, left: bool) -> Option<&MbState> {
        let addr = if left {
            (!mb_addr.is_multiple_of(self.width)).then(|| mb_addr - 1)?
        } else {
            mb_addr.checked_sub(self.width)?
        };
        self.mbs.get(addr.checked_sub(self.first_mb)? as usize)
    }

    /// The block left of (`left`) or above block (`x`, `y`) of a `w` x `h` block grid of the
    /// current macroblock `cur`: the macroblock it is in and its position there.
    #[allow(clippy::too_many_arguments)]
    fn block<'a>(
        &'a self,
        cur: &'a MbState,
        mb_addr: u32,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        left: bool,
    ) -> Option<(&'a MbState, usize, usize)> {
        match (left, x, y) {
            (true, 0, _) => self.get(mb_addr, true).map(|m| (m, w - 1, y)),
            (true, _, _) => Some((cur, x - 1, y)),
            (false, _, 0) => self.get(mb_addr, false).map(|m| (m, x, h - 1)),
            (false, _, _) => Some((cur, x, y - 1)),
        }
    }
}

/// condTermFlagN of a neighbouring macroblock: 0 when it is not available, else `f`.
fn cond(n: Option<&MbState>, f: impl Fn(&MbState) -> bool) -> usize {
    n.map_or(0, |m| usize::from(f(m)))
}

/// CABAC slice_data() from `first_mb` (below PicSizeInMbs): `data` is the slice NAL unit's
/// RBSP, `start` the byte after the cabac_alignment_one_bits. Pushes every macroblock it reads
/// onto `mbs` and returns whether the slice data was read to its end (end_of_slice_flag 1 with
/// the rbsp_stop_one_bit as the last bit the engine read).
pub(super) fn walk_cabac_slice(
    data: &[u8],
    start: usize,
    slice: &SliceParams,
    first_mb: u32,
    slice_qp: i32,
    mbs: &mut Vec<Macroblock>,
    trace: &mut Trace,
) -> bool {
    // Context variables for I and SI slices or by cabac_init_idc (9.3.1.1).
    let column = if slice.slice_type.is_intra() {
        0
    } else {
        match slice.header.cabac_init_idc {
            idc @ 0..=2 => idc as usize + 1,
            _ => return false,
        }
    };
    let mut ctx = [(0, 0); 1024];
    for (c, mn) in ctx.iter_mut().zip(&CABAC_INIT_MN) {
        let (m, n) = mn[column];
        *c = cabac_init_ctx((i32::from(m), i32::from(n)), slice_qp);
    }
    let Some(d) = CabacDecoder::new(data, start) else {
        return false;
    };
    let mut e = Engine { d, ctx };
    let data_start = start * 8;
    let mut nb = Neighbours {
        first_mb,
        width: slice.pic_width_in_mbs,
        mbs: Vec::new(),
    };
    let b_slice = slice.slice_type.is_b();
    // QP_Y,PRED: SliceQPY for the first macroblock of the slice (7.4.5).
    let mut qp = slice_qp;
    // The previous macroblock in decoding order has a non-zero mb_qp_delta (9.3.3.1.1.5).
    let mut prev_dqp = false;
    let mut mb_addr = first_mb;
    loop {
        if mb_addr >= slice.pic_size_in_mbs {
            // end_of_slice_flag 0 after the last macroblock of the picture
            return false;
        }
        trace.start(mb_addr, Some(e.d.bit_position() - data_start));
        trace.element(|| {
            let (range, offset) = e.d.state();
            format!("r{range}:{offset}")
        });
        let skip = if slice.slice_type.is_intra() {
            false
        } else {
            // mb_skip_flag: condTermFlagN is 0 for an unavailable or skipped neighbour.
            let not_skipped = |n| cond(n, |m: &MbState| !m.skip);
            let inc = not_skipped(nb.get(mb_addr, true)) + not_skipped(nb.get(mb_addr, false));
            let Some(bin) = e.bin(if b_slice { 24 } else { 11 } + inc) else {
                return false;
            };
            trace.element(|| format!("k{bin}"));
            bin == 1
        };
        let (mb, state) = if skip {
            prev_dqp = false;
            let mb = skipped_mb(mb_addr, slice.pic_width_in_mbs, slice.header, qp as i16);
            (mb, MbState::skipped(b_slice))
        } else {
            match cabac_macroblock(&mut e, slice, &nb, mb_addr, &mut qp, &mut prev_dqp, trace) {
                Some(r) => r,
                None => return false,
            }
        };
        mbs.push(mb);
        nb.mbs.push(state);
        match e.terminate() {
            Some(true) => return e.d.ends_at_stop_bit(),
            Some(false) => {}
            None => return false,
        }
        mb_addr += 1;
    }
}

/// mb_type of an I macroblock (Table 9-36): in an I slice with ctxIdxOffset 3 (`ctx` = bin 0's
/// ctxIdx, then 6, 7, 8, 9, 10), as the suffix of a P / SP or B mb_type with ctxIdxOffset 17 or
/// 32 (`ctx` = 17 / 32, then +1, +2, +2, +3, +3). Table 9-39.
fn i_mb_type_bins(e: &mut Engine, ctx: [usize; 6]) -> Option<u32> {
    if e.bin(ctx[0])? == 0 {
        return Some(0); // I_NxN
    }
    if e.terminate()? {
        return Some(25); // I_PCM
    }
    let luma = u32::from(e.bin(ctx[1])?);
    let mut chroma = u32::from(e.bin(ctx[2])?);
    if chroma == 1 {
        chroma += u32::from(e.bin(ctx[3])?);
    }
    let pred = 2 * u32::from(e.bin(ctx[4])?) + u32::from(e.bin(ctx[5])?);
    Some(1 + pred + 4 * chroma + 12 * luma)
}

/// mb_type (9.3.2.5, Tables 9-36, 9-37; ctxIdx Table 9-39 with 9.3.3.1.1.3 for bin 0).
fn read_mb_type(
    e: &mut Engine,
    slice_type: SliceType,
    left: Option<&MbState>,
    up: Option<&MbState>,
) -> Option<u32> {
    match slice_type {
        SliceType::I => {
            let inc = cond(left, |m| !m.i_nxn) + cond(up, |m| !m.i_nxn);
            i_mb_type_bins(e, [3 + inc, 6, 7, 8, 9, 10])
        }
        SliceType::B => {
            let inc = cond(left, |m| !m.b_direct) + cond(up, |m| !m.b_direct);
            if e.bin(27 + inc)? == 0 {
                return Some(0); // B_Direct_16x16
            }
            if e.bin(30)? == 0 {
                return Some(1 + u32::from(e.bin(32)?)); // B_L0_16x16, B_L1_16x16
            }
            let mut bits = u32::from(e.bin(31)?) << 3;
            for shift in [2, 1, 0] {
                bits |= u32::from(e.bin(32)?) << shift;
            }
            Some(match bits {
                0..=7 => bits + 3,
                13 => 23 + i_mb_type_bins(e, [32, 33, 34, 34, 35, 35])?,
                14 => 11,
                15 => 22,
                _ => ((bits << 1) | u32::from(e.bin(32)?)) - 4,
            })
        }
        _ => {
            if e.bin(14)? == 1 {
                return Some(5 + i_mb_type_bins(e, [17, 18, 19, 19, 20, 20])?);
            }
            Some(if e.bin(15)? == 0 {
                3 * u32::from(e.bin(16)?) // P_L0_16x16, P_8x8
            } else {
                2 - u32::from(e.bin(17)?) // P_L0_L0_8x16, P_L0_L0_16x8
            })
        }
    }
}

/// sub_mb_type (Table 9-38; ctxIdx 21..23 in P / SP slices, 36..39 in B slices).
fn read_sub_mb_type(e: &mut Engine, b_slice: bool) -> Option<u32> {
    if !b_slice {
        return Some(if e.bin(21)? == 1 {
            0
        } else if e.bin(22)? == 0 {
            1
        } else if e.bin(23)? == 1 {
            2
        } else {
            3
        });
    }
    if e.bin(36)? == 0 {
        return Some(0);
    }
    if e.bin(37)? == 0 {
        return Some(1 + u32::from(e.bin(39)?));
    }
    let mut v = 3;
    if e.bin(38)? == 1 {
        if e.bin(39)? == 1 {
            return Some(11 + u32::from(e.bin(39)?));
        }
        v += 4;
    }
    v += 2 * u32::from(e.bin(39)?);
    Some(v + u32::from(e.bin(39)?))
}

/// One partition of a macroblock or sub-macroblock: its prediction and its top-left 4x4 block
/// and size in 4x4 blocks.
#[derive(Clone, Copy)]
struct Part {
    pred: Pred,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Part {
    /// The 4x4 blocks (raster index) it covers.
    fn blocks(self) -> impl Iterator<Item = usize> {
        (self.y..self.y + self.h)
            .flat_map(move |y| (self.x..self.x + self.w).map(move |x| y * 4 + x))
    }
}

/// Sub-macroblock partition size in 4x4 blocks of a sub_mb_type (Tables 7-17, 7-18).
fn sub_size(b_slice: bool, raw: u32) -> (usize, usize) {
    match (b_slice, raw) {
        (false, 0) | (true, 0..=3) => (2, 2),
        (false, 1) | (true, 4 | 6 | 8) => (2, 1),
        (false, 2) | (true, 5 | 7 | 9) => (1, 2),
        _ => (1, 1),
    }
}

/// ref_idx_lX of partition `p` (9.3.3.1.1.6: ctxIdxInc condTermFlagA + 2 * condTermFlagB, then
/// U with ctxIdx 58, 59). `None` past `num_ref_minus1`.
fn read_ref_idx(
    e: &mut Engine,
    nb: &Neighbours,
    cur: &MbState,
    mb_addr: u32,
    p: Part,
    list: usize,
    num_ref_minus1: u32,
) -> Option<u32> {
    let c = |left| {
        nb.block(cur, mb_addr, p.x, p.y, 4, 4, left)
            .map_or(0, |(m, x, y)| {
                usize::from(m.ref_idx[list][(y / 2) * 2 + x / 2] > 0)
            })
    };
    let inc = c(true) + 2 * c(false);
    let v = if e.bin(54 + inc)? == 0 {
        0
    } else {
        e.unary_rest(num_ref_minus1 + 2, |k| if k == 1 { 58 } else { 59 })?
    };
    (v <= num_ref_minus1).then_some(v)
}

/// mvd_lX of partition `p`, both components (9.3.2.3 UEG3 with uCoff 9 and signedValFlag 1;
/// 9.3.3.1.1.7: bin 0 by absMvdComp of the neighbouring partitions).
/// ctxIdxInc of mvd bin 0 from absMvdComp, the sum of the neighbours' |mvd| (9.3.3.1.1.7).
fn mvd_ctx_inc(sum: u32) -> usize {
    match sum {
        0..=2 => 0,
        3..=32 => 1,
        _ => 2,
    }
}

#[test]
fn mvd_ctx_inc_switches_above_2_and_above_32() {
    let incs: Vec<usize> = [0, 2, 3, 32, 33, u32::MAX].map(mvd_ctx_inc).to_vec();
    assert_eq!(incs, [0, 0, 1, 1, 2, 2]);
}

fn read_mvd(
    e: &mut Engine,
    nb: &Neighbours,
    cur: &MbState,
    mb_addr: u32,
    p: Part,
    list: usize,
) -> Option<[i32; 2]> {
    let mut out = [0; 2];
    for (comp, v) in out.iter_mut().enumerate() {
        let abs = |left| {
            nb.block(cur, mb_addr, p.x, p.y, 4, 4, left)
                .map_or(0, |(m, x, y)| m.mvd[list][y * 4 + x][comp])
        };
        let inc = mvd_ctx_inc(abs(true) + abs(false));
        let base = if comp == 0 { 40 } else { 47 };
        if e.bin(base + inc)? == 0 {
            continue;
        }
        let prefix = e.unary_rest(9, |k| base + [3, 4, 5, 6][(k as usize - 1).min(3)])?;
        let mut abs_v = prefix;
        if prefix == 9 {
            abs_v = abs_v.checked_add(e.exp_golomb(3)?)?;
        }
        // |mvd| is at most 2^15 in a conformant stream (the range of 7.4.5.1 in quarter samples).
        if abs_v > 1 << 16 {
            return None;
        }
        *v = if e.bypass()? == 1 {
            -(abs_v as i32)
        } else {
            abs_v as i32
        };
    }
    Some(out)
}

/// The motion syntax a macroblock gives the overlay: first ref_idx and mvd per list.
#[derive(Default)]
struct Motion {
    ref_idx: [Option<i8>; 2],
    mvd: [Option<MotionVector>; 2],
}

/// mb_pred() of an inter macroblock or sub_mb_pred() (7.3.5.1, 7.3.5.2) over `parts` (each
/// 8x8 quadrant's `ref_part` carries its ref_idx; `read_ref[list]` false for P_8x8ref0's list
/// 0). Fills `cur`'s ref_idx and mvd.
#[allow(clippy::too_many_arguments)]
fn read_motion(
    e: &mut Engine,
    slice: &SliceParams,
    nb: &Neighbours,
    cur: &mut MbState,
    mb_addr: u32,
    ref_parts: &[Part],
    mvd_parts: &[Part],
    read_ref: [bool; 2],
    trace: &mut Trace,
) -> Option<Motion> {
    let mut m = Motion::default();
    for list in 0..2 {
        for &p in ref_parts.iter().filter(|p| p.pred.uses(list)) {
            let n = slice.num_ref[list];
            let v = if read_ref[list] && n > 0 {
                let v = read_ref_idx(e, nb, cur, mb_addr, p, list, n)?;
                trace.element(|| format!("r{list}={v}"));
                v
            } else {
                0
            };
            let v = v.min(127) as i8;
            m.ref_idx[list].get_or_insert(v);
            for q in p.blocks() {
                cur.ref_idx[list][(q / 8) * 2 + (q % 4) / 2] = v;
            }
        }
    }
    for list in 0..2 {
        for &p in mvd_parts.iter().filter(|p| p.pred.uses(list)) {
            let [x, y] = read_mvd(e, nb, cur, mb_addr, p, list)?;
            trace.element(|| format!("m{list}={x},{y}"));
            m.mvd[list].get_or_insert(MotionVector::new(x, y));
            for b in p.blocks() {
                cur.mvd[list][b] = [x.unsigned_abs(), y.unsigned_abs()];
            }
        }
    }
    Some(m)
}

/// mb_qp_delta (9.3.2.7 U with the mapping of Table 9-3; ctxIdx 60 + 9.3.3.1.1.5, then 62, 63).
fn read_mb_qp_delta(e: &mut Engine, prev_dqp: bool, max: i32) -> Option<i32> {
    if e.bin(60 + usize::from(prev_dqp))? == 0 {
        return Some(0);
    }
    let limit = 2 * max as u32 + 2;
    let k = e.unary_rest(limit, |k| if k == 1 { 62 } else { 63 })?;
    if k >= limit {
        return None;
    }
    let v = k.div_ceil(2) as i32;
    Some(if k % 2 == 1 { v } else { -v })
}

/// What residual() needs of the macroblock.
struct Shape {
    intra16x16: bool,
    transform_8x8: bool,
}

/// One residual_block_cabac() (7.3.5.3.3): coded_block_flag (with ctxIdxInc `cbf_inc`, or
/// inferred 1 when `None`), significance map and levels of a block of ctxBlockCat `cat` with
/// `max` coefficients. Returns coded_block_flag; `levels` gets the coefficients by
/// levelListIdx.
fn residual_block(
    e: &mut Engine,
    cat: usize,
    field: bool,
    cbf_inc: Option<usize>,
    max: usize,
    num_c8x8: usize,
    levels: &mut [i32; 64],
) -> Option<bool> {
    *levels = [0; 64];
    if let Some(inc) = cbf_inc {
        if e.bin(CBF[cat] + inc)? == 0 {
            return Some(false);
        }
    }
    let f = usize::from(field);
    let eight = matches!(cat, 5 | 9 | 13);
    let sig_inc = |i: usize| match cat {
        3 => (i / num_c8x8).min(2),
        _ if eight => usize::from(if field {
            SIG8X8_FIELD[i]
        } else {
            SIG8X8_FRAME[i]
        }),
        _ => i,
    };
    let last_inc = |i: usize| match cat {
        3 => (i / num_c8x8).min(2),
        _ if eight => usize::from(LAST8X8[i]),
        _ => i,
    };
    let mut significant = [false; 64];
    let mut num_coeff = max;
    let mut i = 0;
    while i + 1 < num_coeff {
        if e.bin(SIG[f][cat] + sig_inc(i))? == 1 {
            significant[i] = true;
            if e.bin(LAST[f][cat] + last_inc(i))? == 1 {
                num_coeff = i + 1;
            }
        }
        i += 1;
    }
    significant[num_coeff - 1] = true;
    let (mut gt1, mut eq1) = (0usize, 0usize);
    let max_gt1 = if cat == 3 { 3 } else { 4 };
    for i in (0..num_coeff).rev().filter(|&i| significant[i]) {
        let inc0 = if gt1 != 0 { 0 } else { (1 + eq1).min(4) };
        let mut abs_minus1 = 0;
        if e.bin(ABS[cat] + inc0)? == 1 {
            let ctx = ABS[cat] + 5 + gt1.min(max_gt1);
            abs_minus1 = e.unary_rest(14, |_| ctx)?;
            if abs_minus1 == 14 {
                abs_minus1 = abs_minus1.checked_add(e.exp_golomb(0)?)?;
            }
        }
        let abs = i64::from(abs_minus1) + 1;
        if abs > 1 << 22 {
            return None;
        }
        levels[i] = if e.bypass()? == 1 { -abs } else { abs } as i32;
        if abs == 1 {
            eq1 += 1;
        } else {
            gt1 += 1;
        }
    }
    Some(true)
}

/// coded_block_flag ctxIdxInc (9.3.3.1.1.9): condTermFlagA + 2 * condTermFlagB, each from
/// `flag` of the neighbouring block's macroblock and position (`at`), 1 for an unavailable
/// macroblock when the current one is intra and for an I_PCM one, else 0 when unavailable.
fn cbf_inc<'a>(
    intra: bool,
    a: Option<(&'a MbState, usize, usize)>,
    b: Option<(&'a MbState, usize, usize)>,
    flag: impl Fn(&MbState, usize, usize) -> bool,
) -> usize {
    let c = |n: Option<(&MbState, usize, usize)>| match n {
        None => usize::from(intra),
        Some((m, _, _)) if m.pcm => 1,
        Some((m, x, y)) => usize::from(flag(m, x, y)),
    };
    c(a) + 2 * c(b)
}

/// residual_luma() (7.3.5.3.1) of plane `p` (luma; Cb, Cr with ChromaArrayType 3).
#[allow(clippy::too_many_arguments)]
fn residual_luma(
    e: &mut Engine,
    slice: &SliceParams,
    nb: &Neighbours,
    cur: &mut MbState,
    mb_addr: u32,
    shape: &Shape,
    p: usize,
    trace: &mut Trace,
) -> Option<()> {
    let [cat_dc, cat_ac, cat_4x4, cat_8x8] = LUMA_CATS[p];
    let field = slice.header.field_pic_flag;
    let mut levels = [0; 64];
    if shape.intra16x16 {
        let inc = cbf_inc(
            cur.intra,
            nb.get(mb_addr, true).map(|m| (m, 0, 0)),
            nb.get(mb_addr, false).map(|m| (m, 0, 0)),
            |m, _, _| m.cbf_dc[p],
        );
        let coded = residual_block(e, cat_dc, field, Some(inc), 16, 1, &mut levels)?;
        cur.cbf_dc[p] = coded;
        trace.cabac_block(KIND[cat_dc], Some(coded), &levels[..16]);
    }
    for b8 in 0..4 {
        if cur.cbp_luma & (1 << b8) == 0 {
            continue;
        }
        let (bx, by) = (b8 % 2, b8 / 2);
        if shape.transform_8x8 {
            // coded_block_flag of an 8x8 block is coded only with ChromaArrayType 3.
            let inc = (slice.chroma_array_type == 3).then(|| {
                let n = |left| nb.block(cur, mb_addr, bx, by, 2, 2, left);
                cbf_inc(cur.intra, n(true), n(false), |m, x, y| {
                    m.transform_8x8 && m.cbf8[p][y * 2 + x]
                })
            });
            let coded = residual_block(e, cat_8x8, field, inc, 64, 1, &mut levels)?;
            cur.cbf8[p][b8] = coded;
            for k in 0..4 {
                let (x, y) = block_xy(b8 * 4 + k);
                cur.cbf[p][y * 4 + x] = coded;
            }
            trace.cabac_block(KIND[cat_8x8], inc.map(|_| coded), &levels);
            continue;
        }
        for k in 0..4 {
            let (x, y) = block_xy(b8 * 4 + k);
            let n = |left| nb.block(cur, mb_addr, x, y, 4, 4, left);
            let inc = cbf_inc(cur.intra, n(true), n(false), |m, x, y| m.cbf[p][y * 4 + x]);
            let (cat, max) = if shape.intra16x16 {
                (cat_ac, 15)
            } else {
                (cat_4x4, 16)
            };
            let coded = residual_block(e, cat, field, Some(inc), max, 1, &mut levels)?;
            cur.cbf[p][y * 4 + x] = coded;
            trace.cabac_block(KIND[cat], Some(coded), &levels[..max]);
        }
    }
    Some(())
}

/// residual(0, 15) (7.3.5.3) with CABAC.
fn residual(
    e: &mut Engine,
    slice: &SliceParams,
    nb: &Neighbours,
    cur: &mut MbState,
    mb_addr: u32,
    shape: &Shape,
    trace: &mut Trace,
) -> Option<()> {
    residual_luma(e, slice, nb, cur, mb_addr, shape, 0, trace)?;
    match slice.chroma_array_type {
        1 | 2 => {
            let (w, h) = slice.chroma_blocks();
            let num_c8x8 = h / 2;
            let field = slice.header.field_pic_flag;
            let mut levels = [0; 64];
            if cur.cbp_chroma != 0 {
                for c in 0..2 {
                    let n = |left| nb.get(mb_addr, left).map(|m| (m, 0, 0));
                    let inc = cbf_inc(cur.intra, n(true), n(false), |m, _, _| m.cbf_dc[1 + c]);
                    let max = 4 * num_c8x8;
                    let coded = residual_block(e, 3, field, Some(inc), max, num_c8x8, &mut levels)?;
                    cur.cbf_dc[1 + c] = coded;
                    trace.cabac_block(KIND[3], Some(coded), &levels[..max]);
                }
            }
            if cur.cbp_chroma == 2 {
                for c in 0..2 {
                    for blk in 0..w * h {
                        let (x, y) = (blk % w, blk / w);
                        let n = |left| nb.block(cur, mb_addr, x, y, w, h, left);
                        let inc = cbf_inc(cur.intra, n(true), n(false), |m, x, y| {
                            m.cbf[1 + c][y * w + x]
                        });
                        let coded = residual_block(e, 4, field, Some(inc), 15, 1, &mut levels)?;
                        cur.cbf[1 + c][blk] = coded;
                        trace.cabac_block(KIND[4], Some(coded), &levels[..15]);
                    }
                }
            }
        }
        3 => {
            residual_luma(e, slice, nb, cur, mb_addr, shape, 1, trace)?;
            residual_luma(e, slice, nb, cur, mb_addr, shape, 2, trace)?;
        }
        _ => {}
    }
    Some(())
}

/// The partitions of an inter mb_type with partition predictions `preds` (Table 7-13, 7-14):
/// 16x16, 16x8 or 8x16.
fn mb_parts(mb_type: MbType, raw: u32, b_slice: bool, preds: &[Pred]) -> Vec<Part> {
    let horizontal = if b_slice {
        mb_type == MbType::B16x8
    } else {
        raw == 1
    };
    match preds {
        [p] => vec![Part {
            pred: *p,
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        }],
        [a, b] if horizontal => vec![
            Part {
                pred: *a,
                x: 0,
                y: 0,
                w: 4,
                h: 2,
            },
            Part {
                pred: *b,
                x: 0,
                y: 2,
                w: 4,
                h: 2,
            },
        ],
        [a, b] => vec![
            Part {
                pred: *a,
                x: 0,
                y: 0,
                w: 2,
                h: 4,
            },
            Part {
                pred: *b,
                x: 2,
                y: 0,
                w: 2,
                h: 4,
            },
        ],
        _ => Vec::new(),
    }
}

/// macroblock_layer() (7.3.5) of a CABAC macroblock with mb_skip_flag 0 at `mb_addr`. `qp` is
/// QP_Y,PRED on entry and the macroblock's QP_Y after it; `prev_dqp` whether the previous
/// macroblock's mb_qp_delta is non-zero, then this one's. `None` when a bin does not decode or a
/// value is out of its range.
fn cabac_macroblock(
    e: &mut Engine,
    slice: &SliceParams,
    nb: &Neighbours,
    mb_addr: u32,
    qp: &mut i32,
    prev_dqp: &mut bool,
    trace: &mut Trace,
) -> Option<(Macroblock, MbState)> {
    let (left, up) = (nb.get(mb_addr, true), nb.get(mb_addr, false));
    let raw = read_mb_type(e, slice.slice_type, left, up)?;
    trace.element(|| format!("t{raw}"));
    let b_slice = slice.slice_type.is_b();
    let (mb_type, syntax) = match slice.slice_type {
        SliceType::I => i_mb_type(raw),
        SliceType::B => b_mb_type(raw),
        _ => p_mb_type(raw),
    }?;
    let mut mb = Macroblock::at(mb_addr, slice.pic_width_in_mbs, mb_type, false, None);
    let mut cur = MbState::new(mb_type.is_intra());
    cur.i_nxn = mb_type == MbType::I4x4;
    cur.b_direct = mb_type == MbType::BDirect;

    let mut shape = Shape {
        intra16x16: false,
        transform_8x8: false,
    };
    let mut read_cbp = true;
    let mut inter_8x8_allowed = false;
    let chroma_pred = matches!(slice.chroma_array_type, 1 | 2);
    match syntax {
        MbSyntaxKind::Pcm => {
            let chroma_samples = match slice.chroma_array_type {
                1 => 2 * 64,
                2 => 2 * 128,
                3 => 2 * 256,
                _ => 0,
            };
            let bits = 256 * slice.bit_depth[0] + chroma_samples * slice.bit_depth[1];
            e.d.skip_pcm(bits)?;
            trace.element(|| "pcm".into());
            cur.pcm = true;
            *prev_dqp = false;
            // mb_qp_delta is absent and inferred 0 (7.4.5): QP_Y = QP_Y,PRED.
            mb.qp = Some(*qp as i16);
            return Some((mb, cur));
        }
        MbSyntaxKind::IntraNxN => {
            if slice.transform_8x8_mode {
                let inc = cond(left, |m| m.transform_8x8) + cond(up, |m| m.transform_8x8);
                cur.transform_8x8 = e.bin(399 + inc)? == 1;
                trace.element(|| format!("x{}", u8::from(cur.transform_8x8)));
            }
            let mut modes = String::new();
            for _ in 0..if cur.transform_8x8 { 4 } else { 16 } {
                if e.bin(68)? == 1 {
                    modes.push('.');
                } else {
                    let rem = e.bin(69)? | (e.bin(69)? << 1) | (e.bin(69)? << 2);
                    modes.push(char::from(b'0' + rem));
                }
            }
            trace.element(|| format!("i{modes}"));
        }
        MbSyntaxKind::Intra16x16 {
            cbp_luma,
            cbp_chroma,
        } => {
            shape.intra16x16 = true;
            cur.cbp_luma = cbp_luma;
            cur.cbp_chroma = cbp_chroma;
            read_cbp = false;
        }
        MbSyntaxKind::Parts(ref preds) => {
            let parts = mb_parts(mb_type, raw, b_slice, preds);
            let motion = if mb_type == MbType::BDirect {
                Motion::default()
            } else {
                read_motion(
                    e, slice, nb, &mut cur, mb_addr, &parts, &parts, [true; 2], trace,
                )?
            };
            set_motion(&mut mb, motion);
            inter_8x8_allowed = mb_type != MbType::BDirect || slice.direct_8x8_inference;
        }
        MbSyntaxKind::Sub { ref0 } => {
            let mut subs = [0; 4];
            for s in &mut subs {
                *s = read_sub_mb_type(e, b_slice)?;
                trace.element(|| format!("s{s}"));
            }
            let mut quads = Vec::new();
            let mut parts = Vec::new();
            let mut no_sub_lt_8x8 = true;
            for (q, &raw) in subs.iter().enumerate() {
                let (pred, _) = sub_mb_type(b_slice, raw)?;
                let (w, h) = sub_size(b_slice, raw);
                let (qx, qy) = ((q % 2) * 2, (q / 2) * 2);
                quads.push(Part {
                    pred,
                    x: qx,
                    y: qy,
                    w: 2,
                    h: 2,
                });
                no_sub_lt_8x8 &= if pred == Pred::Direct {
                    slice.direct_8x8_inference
                } else {
                    (w, h) == (2, 2)
                };
                for j in 0..(2 / w) * (2 / h) {
                    parts.push(Part {
                        pred,
                        x: qx + (j % (2 / w)) * w,
                        y: qy + (j / (2 / w)) * h,
                        w,
                        h,
                    });
                }
            }
            // P_8x8ref0 has no ref_idx_l0: every one is 0 (7.4.5.1).
            let motion = read_motion(
                e,
                slice,
                nb,
                &mut cur,
                mb_addr,
                &quads,
                &parts,
                [!ref0, true],
                trace,
            )?;
            set_motion(&mut mb, motion);
            inter_8x8_allowed = no_sub_lt_8x8;
        }
    }
    if mb_type.is_intra() && chroma_pred {
        let c = |n: Option<&MbState>| cond(n, |m| m.intra && !m.pcm && m.chroma_pred);
        let mut mode = u32::from(e.bin(64 + c(left) + c(up))?);
        if mode == 1 {
            mode = e.unary_rest(3, |_| 67)?;
        }
        cur.chroma_pred = mode != 0;
        trace.element(|| format!("p{mode}"));
    }

    if read_cbp {
        read_coded_block_pattern(e, slice, nb, &mut cur, mb_addr)?;
        trace.element(|| format!("c{}", cur.cbp_luma | (cur.cbp_chroma << 4)));
        if cur.cbp_luma > 0 && slice.transform_8x8_mode && !mb_type.is_intra() && inter_8x8_allowed
        {
            let inc = cond(left, |m| m.transform_8x8) + cond(up, |m| m.transform_8x8);
            cur.transform_8x8 = e.bin(399 + inc)? == 1;
            trace.element(|| format!("x{}", u8::from(cur.transform_8x8)));
        }
    }
    shape.transform_8x8 = cur.transform_8x8;

    if cur.cbp_luma == 0 && cur.cbp_chroma == 0 && !shape.intra16x16 {
        // No mb_qp_delta: inferred 0 (7.4.5), QP_Y = QP_Y,PRED. No residual.
        *prev_dqp = false;
        mb.qp = Some(*qp as i16);
        return Some((mb, cur));
    }
    // mb_qp_delta ranges over -(26 + QpBdOffsetY / 2)..=25 + QpBdOffsetY / 2 (7.4.5).
    let off = slice.qp_bd_offset;
    let delta = read_mb_qp_delta(e, *prev_dqp, 26 + off / 2)?;
    if delta < -(26 + off / 2) || delta > 25 + off / 2 {
        return None;
    }
    trace.element(|| format!("q{delta}"));
    *prev_dqp = delta != 0;
    // 7-37
    *qp = (*qp + delta + 52 + 2 * off).rem_euclid(52 + off) - off;
    residual(e, slice, nb, &mut cur, mb_addr, &shape, trace)?;
    mb.qp = Some(*qp as i16);
    Some((mb, cur))
}

fn set_motion(mb: &mut Macroblock, m: Motion) {
    mb.mvd_l0 = m.mvd[0];
    mb.mvd_l1 = m.mvd[1];
    mb.ref_idx_l0 = m.ref_idx[0];
    mb.ref_idx_l1 = m.ref_idx[1];
}

/// coded_block_pattern (9.3.2.6: prefix FL of the four CodedBlockPatternLuma bits, suffix TU
/// CodedBlockPatternChroma for ChromaArrayType 1 and 2; ctxIdxInc 9.3.3.1.1.4) into `cur`.
fn read_coded_block_pattern(
    e: &mut Engine,
    slice: &SliceParams,
    nb: &Neighbours,
    cur: &mut MbState,
    mb_addr: u32,
) -> Option<()> {
    for b8 in 0..4 {
        let (bx, by) = (b8 % 2, b8 / 2);
        // condTermFlagN: 0 for an unavailable or I_PCM macroblock, or a coded (not skipped)
        // one with the 8x8 block's bit set.
        let c = |left| {
            nb.block(cur, mb_addr, bx, by, 2, 2, left)
                .map_or(0, |(m, x, y)| {
                    usize::from(!m.pcm && (m.skip || m.cbp_luma & (1 << (y * 2 + x)) == 0))
                })
        };
        let inc = c(true) + 2 * c(false);
        cur.cbp_luma |= e.bin(73 + inc)? << b8;
    }
    if matches!(slice.chroma_array_type, 1 | 2) {
        let n = [nb.get(mb_addr, true), nb.get(mb_addr, false)];
        let c = |k: usize, f: &dyn Fn(&MbState) -> bool| cond(n[k], |m| m.pcm || f(m));
        let inc = c(0, &|m| m.cbp_chroma != 0) + 2 * c(1, &|m| m.cbp_chroma != 0);
        if e.bin(77 + inc)? == 1 {
            let inc = c(0, &|m| m.cbp_chroma == 2) + 2 * c(1, &|m| m.cbp_chroma == 2);
            cur.cbp_chroma = 1 + e.bin(81 + inc)?;
        }
    }
    Some(())
}
