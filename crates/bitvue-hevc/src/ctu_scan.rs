//! A CABAC parse of the start of P/B slice segment data (H.265 7.3.8, 9.3), as far as it can go
//! without residual decoding: coding tree units whose coding units are all skipped.
//!
//! For every CTU: sao() (7.3.8.3), the coding quadtree (split_cu_flag, 7.3.8.4) and per coding
//! unit cu_transquant_bypass_flag, cu_skip_flag and merge_idx (7.3.8.5, 7.3.8.6), then
//! end_of_slice_segment_flag and, with wavefront parallel processing (entropy_coding_sync), the
//! end_of_subset_one_bit / byte_alignment() / context synchronisation between CTU rows (9.3.1,
//! 9.3.2.4). At the first coding unit that is not skipped it reads pred_mode_flag and stops:
//! the rest of that CU needs the full residual syntax.
//!
//! The scan starts at the byte after the slice segment header's byte_alignment() (#923: it used
//! to start two bytes into the header). Tiles and dependent slice segments are not scanned.

use crate::pps::Pps;
use crate::slice::{SliceHeader, SliceType};
use crate::sps::Sps;

/// What the scan found in one CTU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtuScan {
    /// Every coding unit has cu_skip_flag 1.
    AllSkip,
    /// The scan stopped at a coding unit with cu_skip_flag 0; `intra` is its pred_mode_flag.
    StoppedAtNonSkip { intra: bool },
}

/// The scan of one slice segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceScan {
    /// slice_segment_address: CtbAddrInRs of `ctus[0]`.
    pub first_ctb: u32,
    /// One entry per CTU in raster order from `first_ctb`.
    pub ctus: Vec<CtuScan>,
    /// end_of_slice_segment_flag 1 after the last entry of `ctus`, followed by
    /// rbsp_slice_segment_trailing_bits(): the scan covered the whole slice segment.
    pub reached_end: bool,
}

/// One coding unit the scan read: its cu_skip_flag, and pred_mode_flag when it is not skipped
/// (the scan stops there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScannedCu {
    /// Luma position of the coding block (x0, y0).
    pub x: u32,
    pub y: u32,
    /// log2CbSize.
    pub log2_size: u8,
    /// cqtDepth (CtDepth).
    pub depth: u8,
    /// cu_skip_flag.
    pub skip: bool,
    /// pred_mode_flag (true: MODE_INTRA) of a coding unit that is not skipped.
    pub intra: Option<bool>,
}

/// Why a slice segment was not scanned, or the scan broke off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// I slice, tiles, or a dependent slice segment.
    Unsupported(&'static str),
    /// The bits do not follow the syntax (the arithmetic decoder left its valid range, an
    /// end_of_subset_one_bit or alignment bit was 0, the data ran out, the slice ran past the
    /// picture).
    Desync(String),
}

type Ctx = (u8, u8);

/// initValue per initType 0, 1, 2 (Tables 9-11 .. 9-37).
const SAO_MERGE_INIT: [u8; 3] = [153, 153, 153];
const SAO_TYPE_INIT: [u8; 3] = [200, 185, 160];
const SPLIT_CU_INIT: [[u8; 3]; 3] = [[139, 141, 157], [107, 139, 126], [107, 139, 126]];
const TRANSQUANT_BYPASS_INIT: [u8; 3] = [154, 154, 154];
const CU_SKIP_INIT: [[u8; 3]; 3] = [[197, 185, 201], [197, 185, 201], [197, 185, 201]];
const MERGE_IDX_INIT: [u8; 3] = [122, 122, 137];
const PRED_MODE_INIT: [u8; 3] = [149, 149, 134];

/// Context initialization (9.3.2.2, 9-6).
fn init_ctx(init_value: u8, slice_qp: i32) -> Ctx {
    let m = 5 * i32::from(init_value >> 4) - 45;
    let n = (i32::from(init_value & 15) << 3) - 16;
    let pre = (((m * slice_qp.clamp(0, 51)) >> 4) + n).clamp(1, 126);
    if pre <= 63 {
        ((63 - pre) as u8, 0)
    } else {
        ((pre - 64) as u8, 1)
    }
}

/// The context variables the scan uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Contexts {
    sao_merge: Ctx,
    sao_type: Ctx,
    split: [Ctx; 3],
    transquant_bypass: Ctx,
    skip: [Ctx; 3],
    merge_idx: Ctx,
    pred_mode: Ctx,
}

impl Contexts {
    fn new(init_type: usize, qp: i32) -> Self {
        let three = |v: [u8; 3]| [init_ctx(v[0], qp), init_ctx(v[1], qp), init_ctx(v[2], qp)];
        Self {
            sao_merge: init_ctx(SAO_MERGE_INIT[init_type], qp),
            sao_type: init_ctx(SAO_TYPE_INIT[init_type], qp),
            split: three(SPLIT_CU_INIT[init_type]),
            transquant_bypass: init_ctx(TRANSQUANT_BYPASS_INIT[init_type], qp),
            skip: three(CU_SKIP_INIT[init_type]),
            merge_idx: init_ctx(MERGE_IDX_INIT[init_type], qp),
            pred_mode: init_ctx(PRED_MODE_INIT[init_type], qp),
        }
    }
}

/// rangeTabLps (Table 9-52, the same as H.264 Table 9-44). Rows 41 and 42 used to read
/// [17, 21, 24, 28] and [16, 20, 23, 26]; with them 7 slice segments of hevc_test and
/// sample_hevc ran into a desync (end_of_slice_segment_flag 0 at the last CTB) that the right
/// values remove (#1130).
#[rustfmt::skip]
static RANGE_TAB_LPS: [[u8; 4]; 64] = [
    [128,176,208,240],[128,167,197,227],[128,158,187,216],[123,150,178,205],
    [116,142,169,195],[111,135,160,185],[105,128,152,175],[100,122,144,166],
    [ 95,116,137,158],[ 90,110,130,150],[ 85,104,123,142],[ 81, 99,117,135],
    [ 77, 94,111,128],[ 73, 89,105,122],[ 69, 85,100,116],[ 66, 80, 95,110],
    [ 62, 76, 90,104],[ 59, 72, 86, 99],[ 56, 69, 81, 94],[ 53, 65, 77, 89],
    [ 51, 62, 73, 85],[ 48, 59, 69, 80],[ 46, 56, 66, 76],[ 43, 53, 63, 72],
    [ 41, 50, 59, 69],[ 39, 48, 56, 65],[ 37, 45, 54, 62],[ 35, 43, 51, 59],
    [ 33, 41, 48, 56],[ 32, 39, 46, 53],[ 30, 37, 43, 50],[ 29, 35, 41, 48],
    [ 27, 33, 39, 45],[ 26, 31, 37, 43],[ 24, 30, 35, 41],[ 23, 28, 33, 39],
    [ 22, 27, 32, 37],[ 21, 26, 30, 35],[ 20, 24, 29, 33],[ 19, 23, 27, 31],
    [ 18, 22, 26, 30],[ 17, 21, 25, 28],[ 16, 20, 23, 27],[ 15, 19, 22, 25],
    [ 14, 18, 21, 24],[ 14, 17, 20, 23],[ 13, 16, 19, 22],[ 12, 15, 18, 21],
    [ 12, 14, 17, 20],[ 11, 14, 16, 19],[ 11, 13, 15, 18],[ 10, 12, 15, 17],
    [ 10, 12, 14, 16],[  9, 11, 13, 15],[  9, 11, 12, 14],[  8, 10, 12, 14],
    [  8,  9, 11, 13],[  7,  9, 11, 12],[  7,  9, 10, 12],[  7,  8, 10, 11],
    [  6,  8,  9, 11],[  6,  7,  9, 10],[  6,  7,  8,  9],[  2,  2,  2,  2],
];

/// transIdxMps / transIdxLps (Table 9-53).
#[rustfmt::skip]
static TRANS_IDX_MPS: [u8; 64] = [
     1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,15,16,
    17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,
    33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,
    49,50,51,52,53,54,55,56,57,58,59,60,61,62,62,63,
];
#[rustfmt::skip]
static TRANS_IDX_LPS: [u8; 64] = [
     0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9,11,11,12,
    13,13,15,15,16,16,18,18,19,19,21,21,22,22,23,24,
    24,25,26,26,27,27,28,29,29,30,30,31,32,32,33,33,
    34,34,35,35,36,36,37,37,38,38,39,39,40,40,41,41,
];

/// The arithmetic decoding engine (9.3.2.5, 9.3.4.3) over RBSP bytes.
struct Engine<'a> {
    data: &'a [u8],
    /// Next bit to read.
    bit: usize,
    range: u32,
    offset: u32,
}

/// Reads past the end that the engine tolerates: the 9-bit look-ahead of the last bins of a slice
/// may reach into missing cabac_zero_words, never further.
const OVERRUN_BITS: usize = 16;

impl<'a> Engine<'a> {
    /// Initialization at byte `start` (9.3.2.5): ivlCurrRange 510, ivlOffset read_bits(9), which
    /// must not be 510 or 511.
    fn new(data: &'a [u8], start: usize) -> Result<Self, ScanError> {
        if start >= data.len() {
            return Err(ScanError::Desync(format!(
                "slice data starts at byte {start}, past the {} bytes of the NAL unit",
                data.len()
            )));
        }
        let mut e = Engine {
            data,
            bit: start * 8,
            range: 510,
            offset: 0,
        };
        for _ in 0..9 {
            e.offset = (e.offset << 1) | e.read_bit()?;
        }
        if e.offset >= 510 {
            return Err(ScanError::Desync(format!(
                "ivlOffset {} at initialization",
                e.offset
            )));
        }
        Ok(e)
    }

    fn read_bit(&mut self) -> Result<u32, ScanError> {
        let byte = self.bit / 8;
        let b = match self.data.get(byte) {
            Some(&v) => u32::from(v >> (7 - self.bit % 8)) & 1,
            None if self.bit < self.data.len() * 8 + OVERRUN_BITS => 0,
            None => return Err(ScanError::Desync("slice data ran out".to_string())),
        };
        self.bit += 1;
        Ok(b)
    }

    fn renorm(&mut self) -> Result<(), ScanError> {
        while self.range < 256 {
            self.range <<= 1;
            self.offset = (self.offset << 1) | self.read_bit()?;
        }
        Ok(())
    }

    /// DecodeDecision (9.3.4.3.2).
    fn decision(&mut self, ctx: &mut Ctx) -> Result<bool, ScanError> {
        let (state, mps) = ctx;
        let lps = u32::from(RANGE_TAB_LPS[*state as usize][((self.range >> 6) & 3) as usize]);
        self.range -= lps;
        let bin = if self.offset >= self.range {
            self.offset -= self.range;
            self.range = lps;
            let bin = 1 - *mps;
            if *state == 0 {
                *mps = 1 - *mps;
            }
            *state = TRANS_IDX_LPS[*state as usize];
            bin
        } else {
            *state = TRANS_IDX_MPS[*state as usize];
            *mps
        };
        self.renorm()?;
        if self.offset >= self.range {
            return Err(ScanError::Desync(format!(
                "ivlOffset {} not below ivlCurrRange {}",
                self.offset, self.range
            )));
        }
        Ok(bin == 1)
    }

    /// DecodeBypass (9.3.4.3.4).
    fn bypass(&mut self) -> Result<bool, ScanError> {
        self.offset = (self.offset << 1) | self.read_bit()?;
        if self.offset >= self.range {
            self.offset -= self.range;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// DecodeTerminate (9.3.4.3.5).
    fn terminate(&mut self) -> Result<bool, ScanError> {
        self.range -= 2;
        if self.offset >= self.range {
            Ok(true)
        } else {
            self.renorm()?;
            Ok(false)
        }
    }

    /// After a terminating bin equal to 1 (9.3.4.3.5): the last bit the engine read into
    /// ivlOffset is the rbsp_stop_one_bit / alignment_bit_equal_to_one, and zero bits follow to
    /// the byte boundary. Returns the byte after them.
    fn finish(&mut self) -> Result<usize, ScanError> {
        let last = self.bit - 1;
        let last_bit = self
            .data
            .get(last / 8)
            .map_or(0, |b| (b >> (7 - last % 8)) & 1);
        if last_bit != 1 {
            return Err(ScanError::Desync(format!(
                "stop / alignment bit at {last} is 0"
            )));
        }
        while !self.bit.is_multiple_of(8) {
            if self.read_bit()? != 0 {
                return Err(ScanError::Desync(format!(
                    "alignment zero bit at {} is 1",
                    self.bit - 1
                )));
            }
        }
        Ok(self.bit / 8)
    }
}

/// Outcome of a coding quadtree.
enum Tree {
    AllSkip,
    Stopped { intra: bool },
}

struct Scanner<'a> {
    engine: Engine<'a>,
    ctx: Contexts,
    pic_w: u32,
    pic_h: u32,
    ctb_log2: u32,
    min_cb_log2: u32,
    width_in_ctbs: u32,
    /// SliceAddrRs.
    slice_addr: u32,
    /// CtDepth and cu_skip_flag per minimum coding block, raster order.
    depth: Vec<u8>,
    skip: Vec<bool>,
    width_in_min_cbs: u32,
    transquant_bypass: bool,
    max_num_merge_cand: u32,
    sao: (bool, bool),
    /// ChromaArrayType != 0.
    chroma: bool,
    bit_depth: (u8, u8),
    /// Every coding unit read so far, in decoding order.
    cus: Vec<ScannedCu>,
}

impl Scanner<'_> {
    fn ctb_addr_of(&self, x: u32, y: u32) -> u32 {
        (y >> self.ctb_log2) * self.width_in_ctbs + (x >> self.ctb_log2)
    }

    /// 6.4.1 for a neighbour of the CU at (x, y) inside the CTU at `cur`: in the picture and in
    /// the slice (left / above neighbours in the same CTU are always decoded before).
    fn available(&self, x: i64, y: i64, cur: u32) -> bool {
        if x < 0 || y < 0 || x >= i64::from(self.pic_w) || y >= i64::from(self.pic_h) {
            return false;
        }
        let addr = self.ctb_addr_of(x as u32, y as u32);
        addr >= self.slice_addr && addr <= cur
    }

    fn min_cb_index(&self, x: u32, y: u32) -> usize {
        ((y >> self.min_cb_log2) * self.width_in_min_cbs + (x >> self.min_cb_log2)) as usize
    }

    /// ctxInc from the left and above neighbours (9.3.4.2.2).
    fn neighbour_inc(&self, x0: u32, y0: u32, cur: u32, cond: impl Fn(usize) -> bool) -> usize {
        let mut inc = 0;
        if self.available(i64::from(x0) - 1, i64::from(y0), cur)
            && cond(self.min_cb_index(x0 - 1, y0))
        {
            inc += 1;
        }
        if self.available(i64::from(x0), i64::from(y0) - 1, cur)
            && cond(self.min_cb_index(x0, y0 - 1))
        {
            inc += 1;
        }
        inc
    }

    /// sao( rx, ry ) (7.3.8.3).
    fn sao(&mut self, rx: u32, ry: u32, cur: u32) -> Result<(), ScanError> {
        let mut merge = false;
        if rx > 0 && cur > self.slice_addr {
            merge = self.engine.decision(&mut self.ctx.sao_merge)?;
        }
        if ry > 0 && !merge && cur >= self.slice_addr + self.width_in_ctbs {
            merge = self.engine.decision(&mut self.ctx.sao_merge)?;
        }
        if merge {
            return Ok(());
        }
        let comps = if self.chroma { 3 } else { 1 };
        let mut chroma_type = 0;
        for c in 0..comps {
            if !((self.sao.0 && c == 0) || (self.sao.1 && c > 0)) {
                continue;
            }
            // sao_type_idx_luma / _chroma: TR cMax 2, first bin context coded, second bypass.
            // Cr (c == 2) has no type of its own: SaoTypeIdx[2] = SaoTypeIdx[1].
            let ty = if c == 2 {
                chroma_type
            } else if !self.engine.decision(&mut self.ctx.sao_type)? {
                0
            } else if self.engine.bypass()? {
                2
            } else {
                1
            };
            if c == 1 {
                chroma_type = ty;
            }
            if ty == 0 {
                continue;
            }
            let depth = if c == 0 {
                self.bit_depth.0
            } else {
                self.bit_depth.1
            };
            let c_max = (1u32 << (u32::from(depth.min(10)) - 5)) - 1;
            let mut abs = [0u32; 4];
            for a in &mut abs {
                while *a < c_max && self.engine.bypass()? {
                    *a += 1;
                }
            }
            if ty == 1 {
                for a in abs {
                    if a != 0 {
                        self.engine.bypass()?; // sao_offset_sign
                    }
                }
                for _ in 0..5 {
                    self.engine.bypass()?; // sao_band_position
                }
            } else if c < 2 {
                for _ in 0..2 {
                    self.engine.bypass()?; // sao_eo_class_luma / _chroma
                }
            }
        }
        Ok(())
    }

    /// coding_quadtree( x0, y0, log2CbSize, cqtDepth ) (7.3.8.4).
    fn quadtree(
        &mut self,
        x0: u32,
        y0: u32,
        log2: u32,
        depth: u8,
        cur: u32,
    ) -> Result<Tree, ScanError> {
        let size = 1u32 << log2;
        let split = if x0 + size <= self.pic_w && y0 + size <= self.pic_h && log2 > self.min_cb_log2
        {
            let d = &self.depth;
            let inc = self.neighbour_inc(x0, y0, cur, |i| d[i] > depth);
            self.engine.decision(&mut self.ctx.split[inc])?
        } else {
            log2 > self.min_cb_log2
        };
        if !split {
            return self.coding_unit(x0, y0, log2, depth, cur);
        }
        let half = size / 2;
        for (x, y) in [
            (x0, y0),
            (x0 + half, y0),
            (x0, y0 + half),
            (x0 + half, y0 + half),
        ] {
            if x < self.pic_w && y < self.pic_h {
                if let Tree::Stopped { intra } = self.quadtree(x, y, log2 - 1, depth + 1, cur)? {
                    return Ok(Tree::Stopped { intra });
                }
            }
        }
        Ok(Tree::AllSkip)
    }

    /// coding_unit() (7.3.8.5) up to cu_skip_flag; prediction_unit() merge_idx (7.3.8.6) for a
    /// skipped CU, pred_mode_flag for the first one that is not.
    fn coding_unit(
        &mut self,
        x0: u32,
        y0: u32,
        log2: u32,
        depth: u8,
        cur: u32,
    ) -> Result<Tree, ScanError> {
        if self.transquant_bypass {
            self.engine.decision(&mut self.ctx.transquant_bypass)?;
        }
        let s = &self.skip;
        let inc = self.neighbour_inc(x0, y0, cur, |i| s[i]);
        let skip = self.engine.decision(&mut self.ctx.skip[inc])?;

        let end_x = (x0 + (1 << log2)).min(self.pic_w);
        let end_y = (y0 + (1 << log2)).min(self.pic_h);
        let step = 1 << self.min_cb_log2;
        for y in (y0..end_y).step_by(step as usize) {
            for x in (x0..end_x).step_by(step as usize) {
                let i = self.min_cb_index(x, y);
                self.depth[i] = depth;
                self.skip[i] = skip;
            }
        }

        let mut cu = ScannedCu {
            x: x0,
            y: y0,
            log2_size: log2 as u8,
            depth,
            skip,
            intra: None,
        };
        if !skip {
            let intra = self.engine.decision(&mut self.ctx.pred_mode)?;
            cu.intra = Some(intra);
            self.cus.push(cu);
            return Ok(Tree::Stopped { intra });
        }
        // merge_idx: TR cMax MaxNumMergeCand - 1, first bin context coded, the rest bypass
        if self.max_num_merge_cand > 1 && self.engine.decision(&mut self.ctx.merge_idx)? {
            let mut v = 1;
            while v < self.max_num_merge_cand - 1 && self.engine.bypass()? {
                v += 1;
            }
        }
        self.cus.push(cu);
        Ok(Tree::AllSkip)
    }
}

/// initType of a P or B slice (9.3.2.2); I slices are not scanned.
fn cabac_init_type(header: &SliceHeader) -> Result<usize, ScanError> {
    match header.slice_type {
        SliceType::I => Err(ScanError::Unsupported("I slice")),
        SliceType::P => Ok(if header.cabac_init_flag { 2 } else { 1 }),
        SliceType::B => Ok(if header.cabac_init_flag { 1 } else { 2 }),
    }
}

impl<'a> Scanner<'a> {
    /// The scanner at the first CTU of the slice segment, PicSizeInCtbsY and SliceQpY.
    fn for_slice(
        sps: &Sps,
        pps: &Pps,
        header: &SliceHeader,
        data: &'a [u8],
        data_offset: usize,
        init_type: usize,
    ) -> Result<(Self, u32, i32), ScanError> {
        let min_cb_log2 = u32::from(sps.log2_min_luma_coding_block_size_minus3) + 3;
        let ctb_log2 = min_cb_log2 + u32::from(sps.log2_diff_max_min_luma_coding_block_size);
        // parse_sps keeps CtbLog2SizeY in 4..=6; a hand-built Sps may not
        if !(4..=6).contains(&ctb_log2) {
            return Err(ScanError::Unsupported("CtbLog2SizeY outside 4..=6"));
        }
        let (pic_w, pic_h) = (
            sps.pic_width_in_luma_samples,
            sps.pic_height_in_luma_samples,
        );
        let width_in_ctbs = pic_w.div_ceil(1 << ctb_log2);
        let total = width_in_ctbs * pic_h.div_ceil(1 << ctb_log2);
        let first_ctb = header.slice_segment_address;
        if first_ctb >= total {
            return Err(ScanError::Desync(format!(
                "slice_segment_address {first_ctb} not below PicSizeInCtbsY {total}"
            )));
        }
        let width_in_min_cbs = pic_w.div_ceil(1 << min_cb_log2);
        let min_cbs = (width_in_min_cbs * pic_h.div_ceil(1 << min_cb_log2)) as usize;
        let qp = 26 + i32::from(pps.init_qp_minus26) + i32::from(header.slice_qp_delta);
        let chroma = !sps.separate_colour_plane_flag
            && sps.chroma_format_idc != crate::sps::ChromaFormat::Monochrome;

        let s = Scanner {
            engine: Engine::new(data, data_offset)?,
            ctx: Contexts::new(init_type, qp),
            pic_w,
            pic_h,
            ctb_log2,
            min_cb_log2,
            width_in_ctbs,
            slice_addr: first_ctb,
            // Decoder state, not output: CtDepth is read only for available neighbours that were
            // decoded (9.3.4.2.2).
            depth: vec![0; min_cbs], // fill-lint: allow (decoder state)
            skip: vec![false; min_cbs],
            width_in_min_cbs,
            transquant_bypass: pps.transquant_bypass_enabled_flag,
            max_num_merge_cand: 5u32
                .saturating_sub(u32::from(header.five_minus_max_num_merge_cand)),
            sao: (header.slice_sao_luma_flag, header.slice_sao_chroma_flag),
            chroma,
            bit_depth: (sps.bit_depth_luma(), sps.bit_depth_chroma()),
            cus: Vec::new(),
        };
        Ok((s, total, qp))
    }
}

/// Scan the slice segment data of a P or B slice segment. `data` is the RBSP after the NAL unit
/// header, `data_offset` the byte where slice_segment_data() starts.
pub fn scan_slice(
    sps: &Sps,
    pps: &Pps,
    header: &SliceHeader,
    data: &[u8],
    data_offset: usize,
) -> Result<SliceScan, ScanError> {
    scan_slice_cus(sps, pps, header, data, data_offset).0
}

/// [`scan_slice`], and every coding unit it read before it ended or broke off, in decoding order:
/// the skipped ones, and the first one that is not skipped with its pred_mode_flag. A coding unit
/// is listed once all of its syntax the scan follows has been read.
pub fn scan_slice_cus(
    sps: &Sps,
    pps: &Pps,
    header: &SliceHeader,
    data: &[u8],
    data_offset: usize,
) -> (Result<SliceScan, ScanError>, Vec<ScannedCu>) {
    let mut cus = Vec::new();
    let scan = scan_slice_into(sps, pps, header, data, data_offset, &mut cus);
    (scan, cus)
}

fn scan_slice_into(
    sps: &Sps,
    pps: &Pps,
    header: &SliceHeader,
    data: &[u8],
    data_offset: usize,
    cus: &mut Vec<ScannedCu>,
) -> Result<SliceScan, ScanError> {
    let init_type = cabac_init_type(header)?;
    if pps.tiles_enabled_flag {
        return Err(ScanError::Unsupported("tiles"));
    }
    if header.dependent_slice_segment_flag {
        return Err(ScanError::Unsupported("dependent slice segment"));
    }

    let first_ctb = header.slice_segment_address;
    let (mut s, total, qp) = Scanner::for_slice(sps, pps, header, data, data_offset, init_type)?;
    let wpp = pps.entropy_coding_sync_enabled_flag;
    let scan = scan_ctus(&mut s, data, (first_ctb, total), qp, init_type, wpp);
    cus.append(&mut s.cus);
    scan
}

/// The CTU loop of slice_segment_data() (7.3.8.1) from `first_ctb`.
fn scan_ctus<'a>(
    s: &mut Scanner<'a>,
    data: &'a [u8],
    (first_ctb, total): (u32, u32),
    qp: i32,
    init_type: usize,
    wpp: bool,
) -> Result<SliceScan, ScanError> {
    let (width_in_ctbs, ctb_log2) = (s.width_in_ctbs, s.ctb_log2);
    let mut wpp_saved: Option<Contexts> = None;
    let mut ctus = Vec::new();
    let mut addr = first_ctb;
    loop {
        let (rx, ry) = (addr % width_in_ctbs, addr / width_in_ctbs);
        if s.sao.0 || s.sao.1 {
            s.sao(rx, ry, addr)?;
        }
        let tree = s.quadtree(rx << ctb_log2, ry << ctb_log2, ctb_log2, 0, addr)?;
        if let Tree::Stopped { intra } = tree {
            ctus.push(CtuScan::StoppedAtNonSkip { intra });
            return Ok(SliceScan {
                first_ctb,
                ctus,
                reached_end: false,
            });
        }
        ctus.push(CtuScan::AllSkip);
        // storage after the second CTB of a row (9.3.2.2 end, 9.3.2.4)
        if wpp && rx == 1 {
            wpp_saved = Some(s.ctx);
        }
        let end_of_slice_segment = s.engine.terminate()?;
        addr += 1;
        if end_of_slice_segment {
            s.engine.finish()?; // rbsp_slice_segment_trailing_bits(): rbsp_stop_one_bit
            return Ok(SliceScan {
                first_ctb,
                ctus,
                reached_end: true,
            });
        }
        if addr >= total {
            return Err(ScanError::Desync(
                "end_of_slice_segment_flag 0 at the last CTB of the picture".to_string(),
            ));
        }
        if wpp && addr.is_multiple_of(width_in_ctbs) {
            if !s.engine.terminate()? {
                return Err(ScanError::Desync("end_of_subset_one_bit is 0".to_string()));
            }
            let next = s.engine.finish()?; // byte_alignment()
            s.engine = Engine::new(data, next)?;
            // synchronisation (9.3.2.4): from the CTB above-right if it is in the slice
            s.ctx = match wpp_saved {
                Some(saved) if width_in_ctbs > 1 && addr + 1 - width_in_ctbs >= first_ctb => saved,
                _ => Contexts::new(init_type, qp),
            };
        }
    }
}

#[cfg(test)]
#[path = "ctu_scan_tests.rs"]
mod tests;
