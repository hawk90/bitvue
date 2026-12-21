//! The picture, slice segment, CTU, coding unit, prediction unit and transform tree levels of
//! the walk (7.3.8.1 - 7.3.8.10, 7.3.8.12); residual_coding() is in `residual.rs`.

use super::contexts::{self as c, Contexts};
use super::engine::Engine;
use super::{CuPred, PictureWalk, PredictionUnit, ScanError, Segment, SegmentWalk, WalkedCu};
use crate::pps::Pps;
use crate::slice::{SliceHeader, SliceType};
use crate::sps::{ChromaFormat, Sps};

type R<T> = Result<T, ScanError>;

/// Largest picture the walk takes, in luma samples (8192x8192; level 6.2 is 8192x4320): its
/// per-4x4 state is a few bytes per block.
const MAX_PICTURE_SAMPLES: u64 = 8192 * 8192;

/// Bits of the per-4x4 `info` array.
const SKIP: u8 = 1;
const INTRA: u8 = 2;
const PCM: u8 = 4;
/// intra_chroma_pred_mode 4 (the chroma mode is derived from the luma mode).
const CHROMA_DM: u8 = 8;

/// Table 8-3: the 4:2:2 chroma intra prediction mode for modeIdc 0..34.
#[rustfmt::skip]
pub(super) static MODE_422: [u8; 35] = [
    0, 1, 2, 2, 2, 2, 3, 5, 7, 8, 10, 11, 13, 15, 16, 18, 19, 20, 21, 22, 23, 23, 24, 24, 25, 25,
    26, 27, 27, 28, 28, 29, 29, 30, 31,
];

/// The values of the SPS the walk uses.
pub(super) struct SeqParams {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) ctb_log2: u32,
    pub(super) min_cb_log2: u32,
    pub(super) min_tb_log2: u32,
    pub(super) max_tb_log2: u32,
    pub(super) w_ctbs: u32,
    pub(super) h_ctbs: u32,
    /// ChromaArrayType.
    pub(super) chroma: u8,
    pub(super) bit_depth_y: u32,
    pub(super) bit_depth_c: u32,
    pub(super) amp: bool,
    /// (PcmBitDepthY, PcmBitDepthC, Log2MinIpcmCbSizeY, Log2MaxIpcmCbSizeY).
    pub(super) pcm: Option<(u32, u32, u32, u32)>,
    pub(super) depth_inter: u32,
    pub(super) depth_intra: u32,
    pub(super) implicit_rdpcm: bool,
    pub(super) explicit_rdpcm: bool,
    pub(super) extended_precision: bool,
    pub(super) persistent_rice: bool,
    pub(super) bypass_alignment: bool,
    pub(super) ts_context: bool,
}

impl SeqParams {
    fn new(sps: &Sps) -> R<Self> {
        if sps.separate_colour_plane_flag {
            return Err(ScanError::Unsupported("separate colour planes"));
        }
        if let Some(scc) = &sps.sps_extension.scc {
            if scc.palette_mode_enabled_flag || scc.sps_curr_pic_ref_enabled_flag {
                return Err(ScanError::Unsupported("screen content coding tools"));
            }
        }
        let min_cb_log2 = u32::from(sps.log2_min_luma_coding_block_size_minus3) + 3;
        let ctb_log2 = min_cb_log2 + u32::from(sps.log2_diff_max_min_luma_coding_block_size);
        let min_tb_log2 = u32::from(sps.log2_min_luma_transform_block_size_minus2) + 2;
        let max_tb_log2 = min_tb_log2 + u32::from(sps.log2_diff_max_min_luma_transform_block_size);
        // 7.4.3.2.1: CtbLog2SizeY 4..=6, MinTbLog2SizeY < MinCbLog2SizeY,
        // MaxTbLog2SizeY <= Min(CtbLog2SizeY, 5)
        if !(4..=6).contains(&ctb_log2)
            || min_tb_log2 >= min_cb_log2
            || max_tb_log2 > ctb_log2.min(5)
            || sps.max_transform_hierarchy_depth_inter > 4
            || sps.max_transform_hierarchy_depth_intra > 4
        {
            return Err(ScanError::Unsupported("SPS block sizes outside 7.4.3.2.1"));
        }
        let (w, h) = (
            sps.pic_width_in_luma_samples,
            sps.pic_height_in_luma_samples,
        );
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PICTURE_SAMPLES {
            return Err(ScanError::Unsupported(
                "picture size outside the walk's limit",
            ));
        }
        let chroma = match sps.chroma_format_idc {
            ChromaFormat::Monochrome => 0,
            ChromaFormat::Chroma420 => 1,
            ChromaFormat::Chroma422 => 2,
            ChromaFormat::Chroma444 => 3,
        };
        let pcm = match (&sps.pcm, sps.pcm_enabled_flag) {
            (Some(p), true) => {
                let min = p.log2_min_pcm_luma_coding_block_size_minus3 + 3;
                let max = min + p.log2_diff_max_min_pcm_luma_coding_block_size;
                Some((
                    u32::from(p.pcm_sample_bit_depth_luma_minus1) + 1,
                    u32::from(p.pcm_sample_bit_depth_chroma_minus1) + 1,
                    min,
                    max.min(5),
                ))
            }
            _ => None,
        };
        // 7.4.3.2.2: without sps_range_extension() every flag is 0
        let range = sps.sps_extension.range.unwrap_or_default(); // fill-lint: allow (7.4.3.2.2)
        Ok(SeqParams {
            w,
            h,
            ctb_log2,
            min_cb_log2,
            min_tb_log2,
            max_tb_log2,
            w_ctbs: w.div_ceil(1 << ctb_log2),
            h_ctbs: h.div_ceil(1 << ctb_log2),
            chroma,
            bit_depth_y: u32::from(sps.bit_depth_luma()),
            bit_depth_c: u32::from(sps.bit_depth_chroma()),
            amp: sps.amp_enabled_flag,
            pcm,
            depth_inter: u32::from(sps.max_transform_hierarchy_depth_inter),
            depth_intra: u32::from(sps.max_transform_hierarchy_depth_intra),
            implicit_rdpcm: range.implicit_rdpcm_enabled_flag,
            explicit_rdpcm: range.explicit_rdpcm_enabled_flag,
            extended_precision: range.extended_precision_processing_flag,
            persistent_rice: range.persistent_rice_adaptation_enabled_flag,
            bypass_alignment: range.cabac_bypass_alignment_enabled_flag,
            ts_context: range.transform_skip_context_enabled_flag,
        })
    }

    fn total(&self) -> u32 {
        self.w_ctbs * self.h_ctbs
    }
}

/// Tiles of the picture (6.5.1): CtbAddrRsToTs, CtbAddrTsToRs, TileId (by CtbAddrInRs) and the
/// first column of each CTB's tile and the tile widths.
pub(super) struct Tiles {
    rs2ts: Vec<u32>,
    ts2rs: Vec<u32>,
    tile_id: Vec<u32>,
    /// Per CtbAddrInRs: first CTB column of its tile, and the tile's width in CTBs.
    col_start: Vec<u32>,
    tile_width: Vec<u32>,
}

impl Tiles {
    fn new(seq: &SeqParams, pps: &Pps) -> R<Self> {
        let (wc, hc) = (seq.w_ctbs, seq.h_ctbs);
        let split = |n: u32, count: u32, uniform: bool, explicit: &[u16]| -> R<Vec<u32>> {
            if count == 0 || count > n {
                return Err(ScanError::Unsupported("tile count outside the picture"));
            }
            let mut bd = vec![0u32];
            if uniform {
                for i in 0..count {
                    bd.push((i + 1) * n / count);
                }
            } else {
                let mut sum = 0u32;
                for k in 0..count as usize - 1 {
                    sum += u32::from(*explicit.get(k).unwrap_or(&0)) + 1;
                    bd.push(sum);
                }
                if sum >= n {
                    return Err(ScanError::Unsupported("tile sizes outside the picture"));
                }
                bd.push(n);
            }
            Ok(bd)
        };
        let (col_bd, row_bd) = match (&pps.tile_config, pps.tiles_enabled_flag) {
            (Some(t), true) => (
                split(
                    wc,
                    u32::from(t.num_columns()),
                    t.uniform_spacing_flag,
                    &t.column_width_minus1,
                )?,
                split(
                    hc,
                    u32::from(t.num_rows()),
                    t.uniform_spacing_flag,
                    &t.row_height_minus1,
                )?,
            ),
            (None, true) => return Err(ScanError::Unsupported("tiles without a tile layout")),
            _ => (vec![0, wc], vec![0, hc]),
        };
        let total = (wc * hc) as usize;
        // every entry is set below (6.5.1)
        let mut rs2ts = vec![0u32; total]; // fill-lint: allow (6.5.1)
        let mut tile_id = vec![0u32; total]; // fill-lint: allow (6.5.1)
        let mut col_start = vec![0u32; total]; // fill-lint: allow (6.5.1)
        let mut tile_width = vec![0u32; total]; // fill-lint: allow (6.5.1)
        let cols = col_bd.len() - 1;
        for rs in 0..total as u32 {
            let (tbx, tby) = (rs % wc, rs / wc);
            let bad = || ScanError::Unsupported("tile boundaries outside the picture");
            let ti = col_bd.windows(2).position(|w| tbx < w[1]).ok_or_else(bad)?;
            let tj = row_bd.windows(2).position(|w| tby < w[1]).ok_or_else(bad)?;
            let mut v = 0;
            for i in 0..ti {
                v += (row_bd[tj + 1] - row_bd[tj]) * (col_bd[i + 1] - col_bd[i]);
            }
            for j in 0..tj {
                v += wc * (row_bd[j + 1] - row_bd[j]);
            }
            v += (tby - row_bd[tj]) * (col_bd[ti + 1] - col_bd[ti]) + tbx - col_bd[ti];
            rs2ts[rs as usize] = v;
            tile_id[rs as usize] = (tj * cols + ti) as u32;
            col_start[rs as usize] = col_bd[ti];
            tile_width[rs as usize] = col_bd[ti + 1] - col_bd[ti];
        }
        let mut ts2rs = vec![0u32; total]; // fill-lint: allow (6.5.1, a permutation of rs2ts)
        for (rs, &ts) in rs2ts.iter().enumerate() {
            ts2rs[ts as usize] = rs as u32;
        }
        Ok(Tiles {
            rs2ts,
            ts2rs,
            tile_id,
            col_start,
            tile_width,
        })
    }

    /// The CTB is the first of its tile.
    fn first_in_tile(&self, rs: u32, wc: u32) -> bool {
        let rs = rs as usize;
        if rs as u32 % wc != self.col_start[rs] {
            return false;
        }
        // the CTB above is in another tile, or there is none
        rs < wc as usize || self.tile_id[rs - wc as usize] != self.tile_id[rs]
    }
}

/// The values of a slice segment the walk uses.
pub(super) struct SegParams {
    pub(super) slice_type: SliceType,
    pub(super) init_type: usize,
    pub(super) qp: i32,
    /// SliceAddrRs.
    pub(super) slice_addr: u32,
    pub(super) max_merge: u32,
    pub(super) num_ref: [u32; 2],
    pub(super) mvd_l1_zero: bool,
    pub(super) sao: (bool, bool),
    pub(super) bypass_enabled: bool,
    pub(super) sign_hiding: bool,
    pub(super) ts_enabled: bool,
    pub(super) log2_max_ts: u32,
    pub(super) cu_qp_delta: bool,
    /// Log2MinCuQpDeltaSize.
    pub(super) qg_log2: u32,
    /// cu_chroma_qp_offset_enabled_flag, Log2MinCuChromaQpOffsetSize,
    /// chroma_qp_offset_list_len_minus1.
    pub(super) cqo: bool,
    pub(super) cqo_log2: u32,
    pub(super) cqo_len_minus1: u32,
    pub(super) cross_component: bool,
    pub(super) wpp: bool,
    pub(super) tiles: bool,
    pub(super) dependent_enabled: bool,
}

impl SegParams {
    fn new(seq: &SeqParams, pps: &Pps, h: &SliceHeader, slice_addr: u32) -> R<Self> {
        if let Some(scc) = &pps.scc {
            if scc.pps_curr_pic_ref_enabled_flag
                || scc.residual_adaptive_colour_transform_enabled_flag
            {
                return Err(ScanError::Unsupported("screen content coding tools"));
            }
        }
        let init_type = match (h.slice_type, h.cabac_init_flag) {
            (SliceType::I, _) => 0,
            (SliceType::P, false) | (SliceType::B, true) => 1,
            (SliceType::P, true) | (SliceType::B, false) => 2,
        };
        let qp_bd = 6 * (seq.bit_depth_y as i32 - 8);
        let qp = 26 + i32::from(pps.init_qp_minus26) + i32::from(h.slice_qp_delta);
        if !(-qp_bd..=51).contains(&qp) {
            return Err(ScanError::Desync(format!("SliceQpY {qp} out of range")));
        }
        // 7.4.3.3.2: without pps_range_extension() every value is 0
        let range = pps.range.clone().unwrap_or_default(); // fill-lint: allow (7.4.3.3.2)
        let diff_qp = u32::from(pps.diff_cu_qp_delta_depth);
        if diff_qp > seq.ctb_log2 - seq.min_cb_log2
            || range.diff_cu_chroma_qp_offset_depth > seq.ctb_log2 - seq.min_cb_log2
            || range.log2_max_transform_skip_block_size_minus2 > 3
        {
            return Err(ScanError::Unsupported("PPS values outside 7.4.3.3"));
        }
        let num_ref = match h.slice_type {
            SliceType::I => [0, 0],
            SliceType::P => [u32::from(h.num_ref_idx_l0_active_minus1) + 1, 0],
            SliceType::B => [
                u32::from(h.num_ref_idx_l0_active_minus1) + 1,
                u32::from(h.num_ref_idx_l1_active_minus1) + 1,
            ],
        };
        Ok(SegParams {
            slice_type: h.slice_type,
            init_type,
            qp,
            slice_addr,
            max_merge: 5u32.saturating_sub(u32::from(h.five_minus_max_num_merge_cand)),
            num_ref,
            mvd_l1_zero: h.mvd_l1_zero_flag,
            sao: (
                h.slice_sao_luma_flag,
                h.slice_sao_chroma_flag && seq.chroma != 0,
            ),
            bypass_enabled: pps.transquant_bypass_enabled_flag,
            sign_hiding: pps.sign_data_hiding_enabled_flag,
            ts_enabled: pps.transform_skip_enabled_flag,
            log2_max_ts: range.log2_max_transform_skip_block_size_minus2 + 2,
            cu_qp_delta: pps.cu_qp_delta_enabled_flag,
            qg_log2: seq.ctb_log2 - diff_qp,
            cqo: h.cu_chroma_qp_offset_enabled_flag,
            cqo_log2: seq.ctb_log2 - range.diff_cu_chroma_qp_offset_depth,
            cqo_len_minus1: range.chroma_qp_offset_list_len_minus1,
            cross_component: range.cross_component_prediction_enabled_flag && seq.chroma == 3,
            wpp: pps.entropy_coding_sync_enabled_flag,
            tiles: pps.tiles_enabled_flag,
            dependent_enabled: pps.dependent_slice_segments_enabled_flag,
        })
    }
}

/// Contexts with the Rice statistics StatCoeff (9.3.2.2), stored and restored together.
type Saved = (Contexts, [u32; 4]);

/// What a coding unit's transform tree needs from the coding unit.
#[derive(Clone, Copy)]
pub(super) struct CuCtx {
    pub(super) intra: bool,
    pub(super) bypass: bool,
    pub(super) part_mode: u8,
    pub(super) max_trafo_depth: u32,
}

pub(super) struct Walker<'a> {
    pub(super) seq: SeqParams,
    tiles: Option<Tiles>,
    /// Per 4x4 block of the picture: CtDepth, flags (SKIP, INTRA, PCM, CHROMA_DM),
    /// IntraPredModeY, IntraPredModeC, QpY.
    g4w: usize,
    depth: Vec<u8>,
    pub(super) info: Vec<u8>,
    pub(super) ipm: Vec<u8>,
    pub(super) cpm: Vec<u8>,
    qp: Vec<i8>,
    /// SliceAddrRs of each CTB once its parsing started; u32::MAX before.
    ctb_slice: Vec<u32>,
    decoded: Vec<bool>,
    wpp_saved: Option<Saved>,
    ds_saved: Option<Saved>,
    /// SliceAddrRs of the last independent slice segment walked without error.
    slice_addr: Option<u32>,
    // State of the slice segment being walked.
    pub(super) p: Option<SegParams>,
    pub(super) engine: Option<Engine<'a>>,
    pub(super) ctx: Contexts,
    pub(super) stat: [u32; 4],
    /// The current CTB (CtbAddrInRs).
    cur_ctb: u32,
    is_cu_qp_delta_coded: bool,
    cu_qp_delta_val: i32,
    is_cqo_coded: bool,
    /// qPY_PRED of the current quantization group.
    qp_pred: i32,
    /// QpY of the last coding unit; whether the next quantization group is the first of a
    /// slice, tile or CTU row (qPY_PREV is SliceQpY then).
    last_qp_y: i32,
    first_qg_pending: bool,
    /// The coding units of the current CTU, and those of the CTUs finished.
    ctu_cus: Vec<WalkedCu>,
    cus: Vec<WalkedCu>,
    segment_index: usize,
    /// Transform unit sizes of the current coding unit.
    tu_log2: Option<(u8, u8)>,
    pub(super) trace: Option<Vec<String>>,
}

/// Run of the walk over a picture.
pub(super) fn walk_picture(sps: &Sps, segments: &[Segment<'_>], trace: bool) -> PictureWalk {
    let seq = match SeqParams::new(sps) {
        Ok(s) => s,
        Err(e) => {
            return PictureWalk {
                segments: segments
                    .iter()
                    .map(|s| SegmentWalk {
                        first_ctb: s.header.slice_segment_address,
                        ctus: 0,
                        result: Err(e.clone()),
                    })
                    .collect(),
                ..Default::default()
            }
        }
    };
    let cells = ((seq.w.div_ceil(4)) * (seq.h.div_ceil(4))) as usize;
    let total = seq.total() as usize;
    let mut w = Walker {
        g4w: seq.w.div_ceil(4) as usize,
        // Decoder state, not output: read only for neighbours that were decoded (6.4.1).
        depth: vec![0; cells], // fill-lint: allow (decoder state)
        info: vec![0; cells],  // fill-lint: allow (decoder state)
        ipm: vec![1; cells],   // fill-lint: allow (decoder state)
        cpm: vec![0; cells],   // fill-lint: allow (decoder state)
        qp: vec![0; cells],    // fill-lint: allow (decoder state)
        ctb_slice: vec![u32::MAX; total],
        decoded: vec![false; total],
        seq,
        tiles: None,
        wpp_saved: None,
        ds_saved: None,
        slice_addr: None,
        p: None,
        engine: None,
        ctx: Contexts::new(0, 26),
        stat: [0; 4],
        cur_ctb: 0,
        is_cu_qp_delta_coded: false,
        cu_qp_delta_val: 0,
        is_cqo_coded: false,
        qp_pred: 0,
        last_qp_y: 0,
        first_qg_pending: true,
        ctu_cus: Vec::new(),
        cus: Vec::new(),
        segment_index: 0,
        tu_log2: None,
        trace: trace.then(Vec::new),
    };
    let mut out = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        w.segment_index = i;
        let mut ctus = 0;
        let result = w.segment(seg, &mut ctus);
        if result.is_err() && !seg.header.dependent_slice_segment_flag {
            // a dependent segment after it cannot be walked
            w.slice_addr = None;
        }
        out.push(SegmentWalk {
            first_ctb: seg.header.slice_segment_address,
            ctus,
            result,
        });
        w.engine = None;
    }
    PictureWalk {
        segments: out,
        cus: w.cus,
        decoded: w.decoded,
        trace: w.trace.unwrap_or_default(), // fill-lint: allow (no trace asked for)
    }
}

/// The byte of the NAL unit payload with emulation prevention bytes (`raw`) where byte `pos`
/// of its RBSP is (the removal of `remove_emulation_prevention_bytes`).
fn raw_position(raw: &[u8], pos: usize) -> usize {
    let (mut i, mut r) = (0usize, 0usize);
    while r < pos && i < raw.len() {
        if i + 2 < raw.len() && raw[i] == 0 && raw[i + 1] == 0 && raw[i + 2] == 3 {
            if r + 2 > pos {
                return i + (pos - r);
            }
            i += 3;
            r += 2;
        } else {
            i += 1;
            r += 1;
        }
    }
    i
}

impl<'a> Walker<'a> {
    pub(super) fn line(&mut self, f: impl FnOnce() -> String) {
        if let Some(t) = self.trace.as_mut() {
            t.push(f());
        }
    }

    pub(super) fn tok(&mut self, f: impl FnOnce() -> String) {
        if let Some(t) = self.trace.as_mut() {
            if let Some(last) = t.last_mut() {
                last.push(' ');
                last.push_str(&f());
            }
        }
    }

    pub(super) fn p(&self) -> &SegParams {
        self.p
            .as_ref()
            .expect("segment parameters are set while walking")
    }

    pub(super) fn e(&mut self) -> &mut Engine<'a> {
        self.engine
            .as_mut()
            .expect("the engine is set while walking")
    }

    pub(super) fn d(&mut self, idx: usize) -> R<bool> {
        let engine = self
            .engine
            .as_mut()
            .expect("the engine is set while walking");
        engine.decision(&mut self.ctx, idx)
    }

    pub(super) fn bypass(&mut self) -> R<bool> {
        self.e().bypass()
    }

    fn ctb_of(&self, x: u32, y: u32) -> u32 {
        (y >> self.seq.ctb_log2) * self.seq.w_ctbs + (x >> self.seq.ctb_log2)
    }

    pub(super) fn cell(&self, x: u32, y: u32) -> usize {
        (y as usize >> 2) * self.g4w + (x as usize >> 2)
    }

    /// 6.4.1 for a left / above neighbour (xN, yN) of a block of the current CTB: in the
    /// picture, in a CTB of the current slice whose parsing started, in the same tile.
    fn available(&self, xn: i64, yn: i64) -> bool {
        if xn < 0 || yn < 0 || xn >= i64::from(self.seq.w) || yn >= i64::from(self.seq.h) {
            return false;
        }
        let n = self.ctb_of(xn as u32, yn as u32) as usize;
        let tiles = self.tiles.as_ref().expect("tiles are set while walking");
        self.ctb_slice[n] == self.p().slice_addr
            && tiles.tile_id[n] == tiles.tile_id[self.cur_ctb as usize]
    }

    /// condL + condA of 9.3.4.2.2 with `cond` on the neighbour's 4x4 block.
    fn neighbour_inc(&self, x0: u32, y0: u32, cond: impl Fn(usize) -> bool) -> usize {
        let mut inc = 0;
        if self.available(i64::from(x0) - 1, i64::from(y0)) && cond(self.cell(x0 - 1, y0)) {
            inc += 1;
        }
        if self.available(i64::from(x0), i64::from(y0) - 1) && cond(self.cell(x0, y0 - 1)) {
            inc += 1;
        }
        inc
    }

    /// Set `f` on every 4x4 block of the w x h area at (x0, y0) inside the picture.
    fn fill(&mut self, x0: u32, y0: u32, w: u32, h: u32, mut f: impl FnMut(&mut Self, usize)) {
        let (x1, y1) = ((x0 + w).min(self.seq.w), (y0 + h).min(self.seq.h));
        for y in (y0..y1).step_by(4) {
            for x in (x0..x1).step_by(4) {
                let i = self.cell(x, y);
                f(self, i);
            }
        }
    }

    fn segment(&mut self, seg: &Segment<'a>, ctus: &mut u32) -> R<()> {
        let h = seg.header;
        let dependent = h.dependent_slice_segment_flag;
        let slice_addr = if dependent {
            self.slice_addr.ok_or(ScanError::Unsupported(
                "dependent slice segment whose slice was not walked",
            ))?
        } else {
            h.slice_segment_address
        };
        let p = SegParams::new(&self.seq, seg.pps, h, slice_addr)?;
        if self.tiles.is_none() {
            self.tiles = Some(Tiles::new(&self.seq, seg.pps)?);
        } else if seg.pps.tiles_enabled_flag
            != self
                .tiles
                .as_ref()
                .is_some_and(|t| t.tile_id.iter().any(|&i| i != 0))
        {
            return Err(ScanError::Unsupported(
                "tile layout changes within the picture",
            ));
        }
        let total = self.seq.total();
        let first = h.slice_segment_address;
        if first >= total {
            return Err(ScanError::Desync(format!(
                "slice_segment_address {first} not below PicSizeInCtbsY {total}"
            )));
        }
        if !dependent {
            self.slice_addr = Some(first);
            self.first_qg_pending = true;
        }
        let wc = self.seq.w_ctbs;
        let (init_type, qp, wpp) = (p.init_type, p.qp, p.wpp);
        let dependent_enabled = p.dependent_enabled;
        self.p = Some(p);
        self.line(|| format!("S - {first} {}", u8::from(dependent)));
        self.engine = Some(Engine::new(seg.data, seg.data_offset)?);
        let tiles_first = self.tiles().first_in_tile(first, wc);
        let width = self.tiles().tile_width[first as usize];
        (self.ctx, self.stat) = match &self.ds_saved {
            Some(ds) if dependent && !tiles_first && (width >= 2 || !wpp) => ds.clone(),
            _ => (Contexts::new(init_type, qp), [0; 4]),
        };

        let mut ts = self.tiles().rs2ts[first as usize];
        let mut substream = 0u32;
        let entry_points: Vec<u64> = h
            .entry_point_offset_minus1
            .iter()
            .map(|&o| u64::from(o) + 1)
            .collect();
        let mut entry_sum = 0u64;
        loop {
            let rs = self.tiles().ts2rs[ts as usize];
            self.cur_ctb = rs;
            let col_start = self.tiles().col_start[rs as usize];
            let first_in_tile = self.tiles().first_in_tile(rs, wc);
            if ts != self.tiles().rs2ts[first as usize] && first_in_tile {
                (self.ctx, self.stat) = (Contexts::new(init_type, qp), [0; 4]);
            }
            if first_in_tile {
                self.first_qg_pending = true;
            } else if wpp && rs % wc == col_start {
                if ts != self.tiles().rs2ts[first as usize] {
                    (self.ctx, self.stat) = (Contexts::new(init_type, qp), [0; 4]);
                }
                // 9.3.2.4: the CTB containing (x0 + CtbSizeY, y0 - CtbSizeY)
                let size = 1u32 << self.seq.ctb_log2;
                let (x0, y0) = ((rs % wc) * size, (rs / wc) * size);
                self.ctb_slice[rs as usize] = self.p().slice_addr;
                if self.available(i64::from(x0 + size), i64::from(y0) - i64::from(size)) {
                    if let Some(saved) = &self.wpp_saved {
                        (self.ctx, self.stat) = saved.clone();
                    }
                }
                self.first_qg_pending = true;
            }
            self.ctb_slice[rs as usize] = self.p().slice_addr;
            let state = self.e().state();
            self.line(|| format!("T {rs} {substream} {state}"));
            self.ctu_cus.clear();
            self.ctu(rs)?;
            let end = self.e().terminate()?;
            // A CTU whose bins reach into the zeros the engine reads past the data (its 9-bit
            // look-ahead) was not in the data: the slice segment was cut.
            if self.e().bit > seg.data.len() * 8 {
                return Err(ScanError::Desync("slice data ran out".to_string()));
            }
            self.decoded[rs as usize] = true;
            self.cus.append(&mut self.ctu_cus);
            *ctus += 1;
            if wpp && rs % wc == col_start + 1 {
                self.wpp_saved = Some((self.ctx.clone(), self.stat));
            }
            if end {
                let last = self.e().bit - 1;
                self.e().finish()?;
                let stop = bitvue_engine::bitreader::rbsp_stop_bit_position(seg.data);
                if stop != Some(last as u64) {
                    return Err(ScanError::Desync(format!(
                        "slice segment data ends at bit {last}, rbsp_stop_one_bit is at {stop:?}"
                    )));
                }
                if dependent_enabled {
                    self.ds_saved = Some((self.ctx.clone(), self.stat));
                }
                if seg.raw.is_some() && substream as usize != entry_points.len() {
                    return Err(ScanError::Desync(format!(
                        "{} substreams, num_entry_point_offsets {}",
                        substream + 1,
                        entry_points.len()
                    )));
                }
                return Ok(());
            }
            ts += 1;
            if ts >= total {
                return Err(ScanError::Desync(
                    "end_of_slice_segment_flag 0 at the last CTB of the picture".to_string(),
                ));
            }
            let next = self.tiles().ts2rs[ts as usize];
            let tiles = self.tiles();
            let new_tile =
                p_tiles(self) && tiles.tile_id[next as usize] != tiles.tile_id[rs as usize];
            let new_row = wpp && next % wc == tiles.col_start[next as usize];
            if new_tile || new_row {
                if !self.e().terminate()? {
                    return Err(ScanError::Desync(format!(
                        "end_of_subset_one_bit is 0 after CTB {rs}"
                    )));
                }
                let next_byte = self.e().finish()?;
                substream += 1;
                if let Some(raw) = seg.raw {
                    let k = substream as usize - 1;
                    let Some(&offset) = entry_points.get(k) else {
                        return Err(ScanError::Desync(format!(
                            "substream {substream} has no entry point (num_entry_point_offsets {})",
                            entry_points.len()
                        )));
                    };
                    entry_sum += offset;
                    let at = raw_position(raw, next_byte) - raw_position(raw, seg.data_offset);
                    if at as u64 != entry_sum {
                        return Err(ScanError::Desync(format!(
                            "substream {substream} starts at slice data byte {at}, entry point {entry_sum}"
                        )));
                    }
                }
                self.engine = Some(Engine::new(seg.data, next_byte)?);
            }
        }
    }

    fn tiles(&self) -> &Tiles {
        self.tiles.as_ref().expect("tiles are set while walking")
    }

    /// coding_tree_unit() (7.3.8.2).
    fn ctu(&mut self, rs: u32) -> R<()> {
        let wc = self.seq.w_ctbs;
        let (rx, ry) = (rs % wc, rs / wc);
        let (sao_y, sao_c) = self.p().sao;
        if sao_y || sao_c {
            self.sao(rx, ry, rs)?;
        }
        let log2 = self.seq.ctb_log2;
        self.quadtree(rx << log2, ry << log2, log2, 0)
    }

    /// sao( rx, ry ) (7.3.8.3).
    fn sao(&mut self, rx: u32, ry: u32, rs: u32) -> R<()> {
        let wc = self.seq.w_ctbs;
        let slice_addr = self.p().slice_addr;
        let tile =
            |w: &Self, n: u32| w.tiles().tile_id[n as usize] == w.tiles().tile_id[rs as usize];
        let mut merge = false;
        if rx > 0 && rs > slice_addr && tile(self, rs - 1) {
            merge = self.d(c::SAO_MERGE)?;
            self.tok(|| format!("sm={}", u8::from(merge)));
        }
        if ry > 0 && !merge && rs - wc >= slice_addr && tile(self, rs - wc) {
            merge = self.d(c::SAO_MERGE)?;
            self.tok(|| format!("sm={}", u8::from(merge)));
        }
        if merge {
            return Ok(());
        }
        let (sao_y, sao_c) = self.p().sao;
        let mut chroma_type = 0;
        for comp in 0..3 {
            if !((sao_y && comp == 0) || (sao_c && comp > 0)) {
                continue;
            }
            // sao_type_idx: TR cMax 2, first bin context coded, second bypass. Cr takes Cb's.
            let ty = if comp == 2 {
                chroma_type
            } else {
                let t = if !self.d(c::SAO_TYPE)? {
                    0
                } else if self.bypass()? {
                    2
                } else {
                    1
                };
                self.tok(|| format!("st={t}"));
                t
            };
            if comp == 1 {
                chroma_type = ty;
            }
            if ty == 0 {
                continue;
            }
            let depth = if comp == 0 {
                self.seq.bit_depth_y
            } else {
                self.seq.bit_depth_c
            };
            let c_max = (1u32 << (depth.min(10) - 5)) - 1;
            let mut abs = [0u32; 4];
            for a in &mut abs {
                while *a < c_max && self.bypass()? {
                    *a += 1;
                }
                let v = *a;
                self.tok(|| format!("so={v}"));
            }
            if ty == 1 {
                for a in abs {
                    if a != 0 {
                        let s = self.bypass()?;
                        self.tok(|| format!("ss={}", u8::from(s)));
                    }
                }
                let band = self.e().bypass_bits(5)?;
                self.tok(|| format!("su={band}"));
            } else if comp < 2 {
                let class = self.e().bypass_bits(2)?;
                self.tok(|| format!("su={class}"));
            }
        }
        Ok(())
    }

    /// coding_quadtree( x0, y0, log2CbSize, cqtDepth ) (7.3.8.4).
    fn quadtree(&mut self, x0: u32, y0: u32, log2: u32, depth: u8) -> R<()> {
        let size = 1u32 << log2;
        let split =
            if x0 + size <= self.seq.w && y0 + size <= self.seq.h && log2 > self.seq.min_cb_log2 {
                let d = &self.depth;
                let inc = self.neighbour_inc(x0, y0, |i| d[i] > depth);
                let s = self.d(c::SPLIT_CU + inc)?;
                self.tok(|| format!("sp={}", u8::from(s)));
                s
            } else {
                log2 > self.seq.min_cb_log2
            };
        let (qg_log2, cqo_log2) = (self.p().qg_log2, self.p().cqo_log2);
        if log2 >= qg_log2 {
            self.start_quantization_group(x0, y0);
        }
        if log2 >= cqo_log2 {
            self.is_cqo_coded = false;
        }
        if !split {
            return self.coding_unit(x0, y0, log2, depth);
        }
        let half = size / 2;
        for (x, y) in [
            (x0, y0),
            (x0 + half, y0),
            (x0, y0 + half),
            (x0 + half, y0 + half),
        ] {
            if x < self.seq.w && y < self.seq.h {
                self.quadtree(x, y, log2 - 1, depth + 1)?;
            }
        }
        Ok(())
    }

    /// IsCuQpDeltaCoded / CuQpDeltaVal reset (7.3.8.4) and qPY_PRED of the quantization group
    /// at (xQg, yQg) (8.6.1).
    fn start_quantization_group(&mut self, xq: u32, yq: u32) {
        self.is_cu_qp_delta_coded = false;
        self.cu_qp_delta_val = 0;
        let prev = if self.first_qg_pending {
            self.p().qp
        } else {
            self.last_qp_y
        };
        let neighbour = |w: &Self, x: i64, y: i64| {
            if w.available(x, y) && w.ctb_of(x as u32, y as u32) == w.cur_ctb {
                i32::from(w.qp[w.cell(x as u32, y as u32)])
            } else {
                prev
            }
        };
        let a = neighbour(self, i64::from(xq) - 1, i64::from(yq));
        let b = neighbour(self, i64::from(xq), i64::from(yq) - 1);
        self.qp_pred = (a + b + 1) >> 1;
    }

    /// QpY of the current coding unit (8.6.1, 8-283).
    fn qp_y(&self) -> i32 {
        let bd = 6 * (self.seq.bit_depth_y as i32 - 8);
        ((self.qp_pred + self.cu_qp_delta_val + 52 + 2 * bd).rem_euclid(52 + bd)) - bd
    }

    /// coding_unit( x0, y0, log2CbSize ) (7.3.8.5).
    fn coding_unit(&mut self, x0: u32, y0: u32, log2: u32, depth: u8) -> R<()> {
        let state = self.e().state();
        self.line(|| format!("U {x0} {y0} {log2} {state}"));
        let n = 1u32 << log2;
        let bypass = if self.p().bypass_enabled {
            let b = self.d(c::TRANSQUANT_BYPASS)?;
            self.tok(|| format!("tq={}", u8::from(b)));
            b
        } else {
            false
        };
        let intra_slice = self.p().slice_type == SliceType::I;
        let skip = if intra_slice {
            false
        } else {
            let info = &self.info;
            let inc = self.neighbour_inc(x0, y0, |i| info[i] & SKIP != 0);
            let s = self.d(c::CU_SKIP + inc)?;
            self.tok(|| format!("sk={}", u8::from(s)));
            s
        };
        self.fill(x0, y0, n, n, |w, i| {
            w.depth[i] = depth;
            w.info[i] = if skip { SKIP } else { 0 };
        });
        let mut cu = WalkedCu {
            x: x0,
            y: y0,
            log2_size: log2 as u8,
            depth,
            pred: CuPred::Skip,
            part_mode: 0,
            pcm: false,
            transquant_bypass: bypass,
            intra_luma: Vec::new(),
            intra_chroma: Vec::new(),
            pus: Vec::new(),
            qp_y: 0,
            tu_log2: None,
            segment: self.segment_index,
        };
        self.tu_log2 = None;
        if skip {
            let pu = self.prediction_unit(x0, y0, n, n, depth, true)?;
            cu.pus.push(pu);
        } else {
            let intra = intra_slice || {
                let m = self.d(c::PRED_MODE)?;
                self.tok(|| format!("pm={}", u8::from(m)));
                m
            };
            if intra {
                self.fill(x0, y0, n, n, |w, i| w.info[i] |= INTRA);
            }
            cu.pred = if intra { CuPred::Intra } else { CuPred::Inter };
            let part = if !intra || log2 == self.seq.min_cb_log2 {
                self.part_mode(intra, log2)?
            } else {
                0
            };
            self.tok(|| format!("pt={part}"));
            cu.part_mode = part;
            let mut pcm = false;
            let mut merge0 = false;
            if intra {
                if let Some((bits_y, bits_c, min, max)) = self.seq.pcm {
                    if part == 0 && (min..=max).contains(&log2) {
                        pcm = self.e().terminate()?;
                        self.tok(|| format!("pcm={}", u8::from(pcm)));
                        if pcm {
                            self.pcm_sample(log2, bits_y, bits_c)?;
                            self.fill(x0, y0, n, n, |w, i| {
                                w.info[i] |= PCM;
                                w.ipm[i] = 1;
                            });
                        }
                    }
                }
                if !pcm {
                    self.intra_modes(&mut cu, x0, y0, n, part)?;
                }
            } else {
                for (px, py, pw, ph) in pu_rects(part, n) {
                    let pu = self.prediction_unit(x0 + px, y0 + py, pw, ph, depth, false)?;
                    cu.pus.push(pu);
                }
                merge0 = cu.pus.first().is_some_and(|pu| pu.merge_idx.is_some());
            }
            cu.pcm = pcm;
            if !pcm {
                let rqt = if !intra && !(part == 0 && merge0) {
                    let r = self.d(c::RQT_ROOT_CBF)?;
                    self.tok(|| format!("rc={}", u8::from(r)));
                    r
                } else {
                    true
                };
                if rqt {
                    let max_trafo_depth = if intra {
                        self.seq.depth_intra + u32::from(part == 3)
                    } else {
                        self.seq.depth_inter
                    };
                    let cu_ctx = CuCtx {
                        intra,
                        bypass,
                        part_mode: part,
                        max_trafo_depth,
                    };
                    self.transform_tree(&cu_ctx, (x0, y0), (x0, y0), log2, 0, 0, [false; 4])?;
                }
            }
        }
        let qp = self.qp_y();
        self.fill(x0, y0, n, n, |w, i| w.qp[i] = qp as i8);
        self.last_qp_y = qp;
        self.first_qg_pending = false;
        cu.qp_y = qp;
        cu.tu_log2 = self.tu_log2;
        self.tok(|| format!("qp={qp}"));
        self.ctu_cus.push(cu);
        Ok(())
    }

    /// part_mode (9.3.3.7, Table 9-43; the context of the AMP bin is ctxInc 3, as in the
    /// reference decoder).
    fn part_mode(&mut self, intra: bool, log2: u32) -> R<u8> {
        if intra {
            return Ok(if self.d(c::PART_MODE)? { 0 } else { 3 });
        }
        if self.d(c::PART_MODE)? {
            return Ok(0);
        }
        let min = log2 == self.seq.min_cb_log2;
        let horizontal = self.d(c::PART_MODE + 1)?;
        if min {
            if horizontal {
                return Ok(1);
            }
            if log2 == 3 {
                return Ok(2);
            }
            return Ok(if self.d(c::PART_MODE + 2)? { 2 } else { 3 });
        }
        let base = if horizontal { 1 } else { 2 };
        if !self.seq.amp || self.d(c::PART_MODE + 3)? {
            return Ok(base);
        }
        let second = self.bypass()?;
        Ok(match (horizontal, second) {
            (true, false) => 4,
            (true, true) => 5,
            (false, false) => 6,
            (false, true) => 7,
        })
    }

    /// pcm_alignment_zero_bits and pcm_sample() (7.3.8.7), then the arithmetic decoder starts
    /// again (9.3.2.5).
    fn pcm_sample(&mut self, log2: u32, bits_y: u32, bits_c: u32) -> R<()> {
        let start = self.e().finish()?;
        let n = 1u64 << log2;
        let mut bits = n * n * u64::from(bits_y);
        if self.seq.chroma != 0 {
            let (sw, sh) = match self.seq.chroma {
                1 => (2, 2),
                2 => (2, 1),
                _ => (1, 1),
            };
            bits += 2 * (n / sw) * (n / sh) * u64::from(bits_c);
        }
        // n is at least 8, so the sample bits fill whole bytes
        let next = start + (bits / 8) as usize;
        self.e().restart(next)
    }

    /// prev_intra_luma_pred_flag, mpm_idx / rem_intra_luma_pred_mode with the most probable
    /// modes (8.4.2) and intra_chroma_pred_mode with IntraPredModeC (8.4.3).
    fn intra_modes(&mut self, cu: &mut WalkedCu, x0: u32, y0: u32, n: u32, part: u8) -> R<()> {
        let parts: &[(u32, u32)] = if part == 3 {
            &[(0, 0), (1, 0), (0, 1), (1, 1)]
        } else {
            &[(0, 0)]
        };
        let pb = if part == 3 { n / 2 } else { n };
        let mut prev = [false; 4];
        for p in prev.iter_mut().take(parts.len()) {
            *p = self.d(c::PREV_INTRA_LUMA)?;
        }
        for (j, &(i, k)) in parts.iter().enumerate() {
            let (xp, yp) = (x0 + i * pb, y0 + k * pb);
            let cand = self.mpm_candidates(xp, yp);
            let mode = if prev[j] {
                let idx = if !self.bypass()? {
                    0
                } else if !self.bypass()? {
                    1
                } else {
                    2
                };
                cand[idx]
            } else {
                let mut m = self.e().bypass_bits(5)? as u8;
                let mut sorted = cand;
                sorted.sort_unstable();
                for s in sorted {
                    if m >= s {
                        m += 1;
                    }
                }
                m
            };
            self.tok(|| format!("ipm={mode}"));
            self.fill(xp, yp, pb, pb, |w, i| w.ipm[i] = mode);
            cu.intra_luma.push(mode);
        }
        let chroma_parts: &[(u32, u32)] = match self.seq.chroma {
            0 => &[],
            3 => parts,
            _ => &[(0, 0)],
        };
        let cpb = if self.seq.chroma == 3 { pb } else { n };
        for &(i, k) in chroma_parts {
            let (xp, yp) = (x0 + i * cpb, y0 + k * cpb);
            let syntax = if !self.d(c::INTRA_CHROMA)? {
                4
            } else {
                self.e().bypass_bits(2)? as u8
            };
            let luma = self.ipm[self.cell(xp, yp)];
            let mode_idc = if syntax == 4 {
                luma
            } else {
                let m = [0u8, 26, 10, 1][syntax as usize];
                if m == luma {
                    34
                } else {
                    m
                }
            };
            let shown = if syntax == 4 { 36 } else { mode_idc };
            self.tok(|| format!("cpm={shown}"));
            let mode_c = if self.seq.chroma == 2 {
                MODE_422[mode_idc as usize]
            } else {
                mode_idc
            };
            self.fill(xp, yp, cpb, cpb, |w, i| {
                w.cpm[i] = mode_c;
                if syntax == 4 {
                    w.info[i] |= CHROMA_DM;
                }
            });
            cu.intra_chroma.push(mode_c);
        }
        Ok(())
    }

    /// candModeList of the prediction block at (xPb, yPb) (8.4.2).
    fn mpm_candidates(&self, xp: u32, yp: u32) -> [u8; 3] {
        let cand = |w: &Self, xn: i64, yn: i64, above: bool| -> u8 {
            if !w.available(xn, yn) {
                return 1;
            }
            let i = w.cell(xn as u32, yn as u32);
            if w.info[i] & INTRA == 0 || w.info[i] & PCM != 0 {
                return 1;
            }
            if above && (yn as u32) < ((yp >> w.seq.ctb_log2) << w.seq.ctb_log2) {
                return 1;
            }
            w.ipm[i]
        };
        let a = cand(self, i64::from(xp) - 1, i64::from(yp), false);
        let b = cand(self, i64::from(xp), i64::from(yp) - 1, true);
        if a == b {
            if a < 2 {
                [0, 1, 26]
            } else {
                [a, 2 + ((a + 29) % 32), 2 + ((a - 2 + 1) % 32)]
            }
        } else {
            let third = if a != 0 && b != 0 {
                0
            } else if a != 1 && b != 1 {
                1
            } else {
                26
            };
            [a, b, third]
        }
    }

    /// prediction_unit( x0, y0, nPbW, nPbH ) (7.3.8.6).
    fn prediction_unit(
        &mut self,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        cu_depth: u8,
        skip: bool,
    ) -> R<PredictionUnit> {
        let mut pu = PredictionUnit {
            x: x0,
            y: y0,
            w,
            h,
            merge_idx: None,
            inter_dir: None,
            ref_idx: [None; 2],
            mvd: [None; 2],
            mvp: [None; 2],
        };
        let merge = skip || {
            let m = self.d(c::MERGE_FLAG)?;
            self.tok(|| format!("mf={}", u8::from(m)));
            m
        };
        if merge {
            let max = self.p().max_merge;
            let mut idx = 0u32;
            if max > 1 && self.d(c::MERGE_IDX)? {
                idx = 1;
                while idx < max - 1 && self.bypass()? {
                    idx += 1;
                }
            }
            self.tok(|| format!("mi={idx}"));
            pu.merge_idx = Some(idx as u8);
            return Ok(pu);
        }
        let dir = if self.p().slice_type == SliceType::B {
            let d = if w + h != 12 && self.d(c::INTER_PRED_IDC + usize::from(cu_depth.min(3)))? {
                3
            } else if self.d(c::INTER_PRED_IDC + 4)? {
                2
            } else {
                1
            };
            self.tok(|| format!("id={d}"));
            d
        } else {
            1
        };
        pu.inter_dir = Some(dir);
        for list in 0..2 {
            if dir & (1 << list) == 0 {
                continue;
            }
            let num = self.p().num_ref[list];
            let mut r = 0;
            if num > 1 {
                if self.d(c::REF_IDX)? {
                    r = 1;
                    if num > 2 && self.d(c::REF_IDX + 1)? {
                        r = 2;
                        while r < num - 1 && self.bypass()? {
                            r += 1;
                        }
                    }
                }
                self.tok(|| format!("rf={r}"));
            }
            pu.ref_idx[list] = Some(r as u8);
            let mvd = if list == 1 && self.p().mvd_l1_zero && dir == 3 {
                (0, 0)
            } else {
                self.mvd_coding()?
            };
            self.tok(|| format!("mvd={},{}", mvd.0, mvd.1));
            pu.mvd[list] = Some(mvd);
            let mvp = self.d(c::MVP_FLAG)?;
            self.tok(|| format!("mp={}", u8::from(mvp)));
            pu.mvp[list] = Some(u8::from(mvp));
        }
        Ok(pu)
    }

    /// k-th order Exp-Golomb bypass bins (9.3.3.3).
    pub(super) fn exp_golomb(&mut self, mut k: u32) -> R<u32> {
        let mut v = 0u32;
        while self.bypass()? {
            if k >= 31 {
                return Err(ScanError::Desync("Exp-Golomb prefix too long".to_string()));
            }
            v += 1 << k;
            k += 1;
        }
        let suffix = self.e().bypass_bits(k)?;
        v.checked_add(suffix)
            .ok_or_else(|| ScanError::Desync("Exp-Golomb value too large".to_string()))
    }

    /// mvd_coding() (7.3.8.9).
    fn mvd_coding(&mut self) -> R<(i32, i32)> {
        let g0 = [self.d(c::MVD_GREATER0)?, self.d(c::MVD_GREATER0)?];
        let mut g1 = [false; 2];
        for k in 0..2 {
            if g0[k] {
                g1[k] = self.d(c::MVD_GREATER1)?;
            }
        }
        let mut out = [0i32; 2];
        for k in 0..2 {
            if g0[k] {
                let mut abs = 1i64;
                if g1[k] {
                    abs = 2 + i64::from(self.exp_golomb(1)?);
                }
                // 7.4.9.9: MvdLX in -2^15 .. 2^15 - 1
                if abs > 1 << 15 {
                    return Err(ScanError::Desync(format!("abs_mvd {abs} out of range")));
                }
                out[k] = if self.bypass()? { -abs } else { abs } as i32;
            }
        }
        Ok((out[0], out[1]))
    }

    /// transform_tree() (7.3.8.8). `parent` holds cbf_cb / cbf_cr of the parent node (two each
    /// for the two 4:2:2 chroma blocks).
    #[allow(clippy::too_many_arguments)]
    fn transform_tree(
        &mut self,
        cu: &CuCtx,
        (x0, y0): (u32, u32),
        base: (u32, u32),
        log2: u32,
        depth: u32,
        blk: u32,
        parent: [bool; 4],
    ) -> R<()> {
        let intra_split = cu.intra && cu.part_mode == 3;
        let inter_split = self.seq.depth_inter == 0 && !cu.intra && cu.part_mode != 0 && depth == 0;
        let split = if log2 <= self.seq.max_tb_log2
            && log2 > self.seq.min_tb_log2
            && depth < cu.max_trafo_depth
            && !(intra_split && depth == 0)
        {
            let s = self.d(c::SPLIT_TRANSFORM + 5 - log2 as usize)?;
            self.tok(|| format!("ts={}", u8::from(s)));
            s
        } else {
            log2 > self.seq.max_tb_log2 || (intra_split && depth == 0) || inter_split
        };
        let chroma = self.seq.chroma;
        let mut cbf = [false; 4]; // cb, cb (second 4:2:2 block), cr, cr (second)
        if (log2 > 2 && chroma != 0) || chroma == 3 {
            for comp in 0..2 {
                if depth == 0 || parent[2 * comp] {
                    let ctx = c::CBF_CHROMA + depth as usize;
                    cbf[2 * comp] = self.d(ctx)?;
                    let v = cbf[2 * comp];
                    self.tok(|| format!("cb{}={}", comp + 1, u8::from(v)));
                    if chroma == 2 && (!split || log2 == 3) {
                        cbf[2 * comp + 1] = self.d(ctx)?;
                        let v = cbf[2 * comp + 1];
                        self.tok(|| format!("cb{}={}", comp + 1, u8::from(v)));
                    }
                }
            }
        }
        if split {
            let half = 1u32 << (log2 - 1);
            for (k, (x, y)) in [
                (x0, y0),
                (x0 + half, y0),
                (x0, y0 + half),
                (x0 + half, y0 + half),
            ]
            .into_iter()
            .enumerate()
            {
                self.transform_tree(cu, (x, y), (x0, y0), log2 - 1, depth + 1, k as u32, cbf)?;
            }
            return Ok(());
        }
        let cbf_luma = if cu.intra || depth != 0 || cbf.iter().any(|&b| b) {
            let v = self.d(c::CBF_LUMA + usize::from(depth == 0))?;
            self.tok(|| format!("cb0={}", u8::from(v)));
            v
        } else {
            true
        };
        let l = log2 as u8;
        self.tu_log2 = Some(self.tu_log2.map_or((l, l), |(a, b)| (a.min(l), b.max(l))));
        self.transform_unit(cu, (x0, y0), base, log2, blk, cbf_luma, cbf, parent)
    }

    /// transform_unit() (7.3.8.10).
    #[allow(clippy::too_many_arguments)]
    fn transform_unit(
        &mut self,
        cu: &CuCtx,
        (x0, y0): (u32, u32),
        (xb, yb): (u32, u32),
        log2: u32,
        blk: u32,
        cbf_luma: bool,
        cbf: [bool; 4],
        parent: [bool; 4],
    ) -> R<()> {
        let chroma = self.seq.chroma;
        let log2c = if chroma == 3 { log2 } else { (log2 - 1).max(2) };
        let chroma_flags = if chroma != 3 && log2 == 2 {
            parent
        } else {
            cbf
        };
        let cbf_chroma = chroma != 0 && chroma_flags.iter().any(|&b| b);
        if !(cbf_luma || cbf_chroma) {
            return Ok(());
        }
        if self.p().cu_qp_delta && !self.is_cu_qp_delta_coded {
            let mut abs = 0u32;
            while abs < 5 && self.d(c::CU_QP_DELTA_ABS + usize::from(abs > 0))? {
                abs += 1;
            }
            if abs == 5 {
                abs += self.exp_golomb(0)?;
            }
            let mut v = abs as i64;
            if abs > 0 && self.bypass()? {
                v = -v;
            }
            // 7.4.9.14: CuQpDeltaVal in -(26 + QpBdOffsetY / 2) .. 25 + QpBdOffsetY / 2
            let half = 3 * (i64::from(self.seq.bit_depth_y) - 8);
            if !(-(26 + half)..=25 + half).contains(&v) {
                return Err(ScanError::Desync(format!("CuQpDeltaVal {v} out of range")));
            }
            self.is_cu_qp_delta_coded = true;
            self.cu_qp_delta_val = v as i32;
            self.tok(|| format!("dq={v}"));
        }
        if self.p().cqo && cbf_chroma && !cu.bypass && !self.is_cqo_coded {
            let mut v = u32::from(self.d(c::CHROMA_QP_OFFSET_FLAG)?);
            let len = self.p().cqo_len_minus1;
            if v == 1 && len > 0 {
                let mut idx = 0;
                while idx < len && self.d(c::CHROMA_QP_OFFSET_IDX)? {
                    idx += 1;
                }
                v += idx;
            }
            self.is_cqo_coded = true;
            self.tok(|| format!("co={v}"));
        }
        if cbf_luma {
            self.residual_coding(cu, x0, y0, log2, 0)?;
        }
        let blocks = if chroma == 2 { 2 } else { 1 };
        if log2 > 2 || chroma == 3 {
            let cell = self.cell(x0, y0);
            let cross = self.p().cross_component
                && cbf_luma
                && (!cu.intra || self.info[cell] & CHROMA_DM != 0);
            for comp in 0..2 {
                if cross {
                    self.cross_comp_pred(comp)?;
                }
                for t in 0..blocks {
                    if cbf[2 * comp + t] {
                        self.residual_coding(
                            cu,
                            x0,
                            y0 + ((t as u32) << log2c),
                            log2c,
                            comp as u32 + 1,
                        )?;
                    }
                }
            }
        } else if blk == 3 {
            for comp in 0..2 {
                for t in 0..blocks {
                    if parent[2 * comp + t] {
                        self.residual_coding(
                            cu,
                            xb,
                            yb + ((t as u32) << log2c),
                            log2c,
                            comp as u32 + 1,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    /// cross_comp_pred( x0, y0, c ) (7.3.8.12).
    fn cross_comp_pred(&mut self, comp: usize) -> R<()> {
        let mut abs = 0usize;
        while abs < 4 && self.d(c::RES_SCALE_ABS + 4 * comp + abs)? {
            abs += 1;
        }
        let mut val = 0i32;
        if abs > 0 {
            let neg = self.d(c::RES_SCALE_SIGN + comp)?;
            val = (1 << (abs - 1)) * if neg { -1 } else { 1 };
        }
        self.tok(|| format!("cc{}={val}", comp + 1));
        Ok(())
    }
}

/// Whether the current slice segment's PPS has tiles.
fn p_tiles(w: &Walker<'_>) -> bool {
    w.p().tiles
}

/// The prediction blocks of a coding block of size `n` for PartMode `part`: (x, y, w, h)
/// relative to the coding block (Table 7-10).
fn pu_rects(part: u8, n: u32) -> Vec<(u32, u32, u32, u32)> {
    let (h, q) = (n / 2, n / 4);
    match part {
        1 => vec![(0, 0, n, h), (0, h, n, h)],
        2 => vec![(0, 0, h, n), (h, 0, h, n)],
        3 => vec![(0, 0, h, h), (h, 0, h, h), (0, h, h, h), (h, h, h, h)],
        4 => vec![(0, 0, n, q), (0, q, n, n - q)],
        5 => vec![(0, 0, n, n - q), (0, n - q, n, q)],
        6 => vec![(0, 0, q, n), (q, 0, n - q, n)],
        7 => vec![(0, 0, n - q, n), (n - q, 0, q, n)],
        _ => vec![(0, 0, n, n)],
    }
}
